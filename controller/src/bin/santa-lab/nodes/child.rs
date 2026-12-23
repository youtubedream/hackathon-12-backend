use crate::{Result, http};
use std::{
    io::{self, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};

#[cfg(target_os = "linux")]
use crate::{
    STATE,
    runtime::{Capture, checked, save},
};
#[cfg(target_os = "linux")]
use std::{collections::BTreeMap, fs, path::PathBuf, thread};

#[cfg(target_os = "linux")]
#[derive(Default)]
pub(crate) struct Deliveries(BTreeMap<String, santa_controller::topology::ChildConfig>);

#[cfg(target_os = "linux")]
impl Deliveries {
    pub fn load() -> Result<Self> {
        match fs::read(format!("{STATE}/delivered.json")) {
            Ok(bytes) => Ok(Self(serde_json::from_slice(&bytes)?)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub fn reconcile(&mut self, graph: &super::Topology) -> Result<()> {
        for (id, old) in &self.0 {
            if graph.children.get(id) != Some(old) {
                let dir = PathBuf::from(format!("{STATE}/captures/{id}"));
                for file in [
                    "delivery.json",
                    "topology.json",
                    "to-child.pcap",
                    "to-api.pcap",
                ] {
                    let _ = fs::remove_file(dir.join(file));
                }
                let _ = fs::remove_dir(dir);
            }
        }
        self.0.retain(|id, c| graph.children.get(id) == Some(c));

        self.save()
    }

    fn save(&self) -> Result<()> {
        save(&format!("{STATE}/delivered.json"), &self.0)
    }
}

#[cfg(target_os = "linux")]
pub(super) struct Child;

#[cfg(target_os = "linux")]
impl super::Node for Child {
    fn matches(&self, id: &str, graph: &super::Topology) -> bool {
        graph.children.contains_key(id)
    }

    fn on_ready(&self, id: &str, lab: &mut super::ReadyLab<'_>) -> Result<()> {
        let graph = lab.graph;
        let c = &graph.children[id];
        if lab.deliveries.0.contains_key(id) {
            return Ok(());
        }
        let hops = graph.hops(id);
        let Some((_, distance)) = hops.get(&c.target).copied() else {
            println!("pending child={id} target={}", c.target);
            return Ok(());
        };
        let (s, left) = graph.neighbors(id).next().unwrap();
        let (d, right) = graph.neighbors(&c.target).next().unwrap();
        let port = graph.apis[&c.target].listen_port;
        let dst = format!("{}:{port}", d.address);
        if lab.test && distance > 1 {
            super::router::test_forwarding(lab, false)?;
            checked(lab.nodes[id].ns.application("expect-blocked").arg(&dst))?;
            super::router::test_forwarding(lab, true)?;
        }
        let (left, right) = if distance == 1 { (s, d) } else { (left, right) };
        let dir = PathBuf::from(format!("{STATE}/captures/{id}"));
        fs::create_dir_all(&dir)?;
        let filter = format!(
            "tcp port {port} and host {} and host {}",
            s.address, d.address
        );
        let ingress = Capture::start(
            &lab.nodes[&left.node].ns,
            &left.name,
            &dir,
            "to-child",
            &filter,
        )?;
        let egress = Capture::start(
            &lab.nodes[&right.node].ns,
            &right.name,
            &dir,
            "to-api",
            &filter,
        )?;
        let mut child = lab.nodes[id].ns.application("child");
        child.args([&dst, &c.wish]);
        if let Some((resolver, _)) = graph
            .equipment
            .iter()
            .filter(|(name, kind)| {
                **kind == santa_controller::equipment::Equipment::Dns && hops.contains_key(*name)
            })
            .min_by_key(|(name, _)| hops[*name].1)
            && let Some((nic, _)) = graph.neighbors(resolver).next()
        {
            child.arg(nic.address.to_string()).arg(&c.target);
        }
        checked(&mut child)?;
        thread::sleep(Duration::from_millis(150));
        ingress.finish()?;
        egress.finish()?;
        fs::write(dir.join("topology.json"), serde_json::to_vec(graph)?)?;
        fs::write(
            dir.join("delivery.json"),
            serde_json::to_vec(&serde_json::json!({
                "id":id,"child":s.address,"api":d.address,"port":port,"wish":c.wish,"hops":distance-1
            }))?,
        )?;

        // One structured line per delivery. The API reads it back from the pod log.
        let report = santa_controller::report::build(
            &santa_controller::report::Delivery {
                child: id,
                target: &c.target,
                wish: &c.wish,
                child_address: s.address,
                api_address: d.address,
                port,
                hops: (distance - 1) as u64,
            },
            &fs::read(dir.join("to-child.pcap"))?,
            &fs::read(dir.join("to-api.pcap"))?,
        )?;
        println!(
            "{}{}",
            santa_controller::report::LOG_PREFIX,
            serde_json::to_string(&report)?
        );

        lab.deliveries.0.insert(id.to_owned(), c.clone());
        lab.deliveries.save()?;
        println!("delivered child={id} target={}", c.target);
        Ok(())
    }
}

pub(crate) fn send(destination: SocketAddr, wish: &str) -> Result<()> {
    let mut stream = TcpStream::connect_timeout(&destination, Duration::from_secs(3))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    println!(
        "child src={} dst={destination} request=\"POST /letters\" wish={wish:?}",
        stream.local_addr()?
    );
    stream.write_all(&http::letter(wish))?;
    http::receive(&mut stream, |data| match http::gift(data)? {
        None => Ok(false),
        Some(gift) if gift == wish => {
            println!("child status=200 gift={gift}");
            Ok(true)
        }
        Some(_) => Err(io::Error::other("unexpected gift")),
    })?;
    Ok(())
}

pub(crate) fn expect_blocked(destination: SocketAddr) -> Result<()> {
    match TcpStream::connect_timeout(&destination, Duration::from_millis(600)) {
        Err(e) if e.kind() == io::ErrorKind::TimedOut => {
            println!("child connection timed out with forwarding disabled");
            Ok(())
        }
        _ => Err("expected TCP timeout with forwarding disabled".into()),
    }
}
