use crate::{
    Result, STATE, desired,
    nodes::{ReadyLab, RunningNode, child::Deliveries},
    runtime::{checked, save},
};
use santa_controller::topology::{Link, Topology};
use std::{collections::BTreeMap, fs, process::Stdio, time::Duration};

#[derive(Default)]
struct Live {
    nodes: BTreeMap<String, RunningNode>,
    links: BTreeMap<String, Link>,
    deliveries: Deliveries,
}

impl Live {
    fn connect(&self, link: &Link, graph: &Topology) -> Result<()> {
        let a = &self.nodes[&link.a.node].ns;
        let b = &self.nodes[&link.b.node].ns;
        a.ip(&[
            "link",
            "add",
            &link.a.name,
            "type",
            "veth",
            "peer",
            "name",
            &link.b.name,
            "netns",
            &b.pid,
        ])?;
        let result = (|| -> Result<()> {
            for (port, peer) in link.ends() {
                let ns = &self.nodes[&port.node].ns;
                let name = &port.name;
                checked(
                    ns.command("ethtool")
                        .args(["-K", name, "tx", "off"])
                        .stdout(Stdio::null()),
                )?;
                if graph.bridge(&port.node).is_none() {
                    let prefix = if graph.bridge(&peer.node).is_some() {
                        32
                    } else {
                        link.prefix_length
                    };
                    ns.ip(&[
                        "addr",
                        "add",
                        &format!("{}/{prefix}", port.address),
                        "dev",
                        name,
                    ])?;
                }
                ns.ip(&["link", "set", name, "up"])?;
                self.nodes[&port.node]
                    .behavior
                    .connected(ns, port, peer, graph)?;
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = a.ip(&["link", "del", &link.a.name]);
        }
        result
    }

    fn sync(&mut self, graph: &Topology) -> Result<()> {
        let removed: Vec<_> = self
            .links
            .iter()
            .filter(|(name, link)| {
                graph.links.get(*name) != Some(*link)
                    || link.ends().iter().any(|(port, _)| {
                        !self.nodes[&port.node].behavior.matches(&port.node, graph)
                    })
            })
            .map(|(name, _)| name.clone())
            .collect();

        for name in removed {
            let link = &self.links[&name];
            self.nodes[&link.a.node]
                .ns
                .ip(&["link", "del", &link.a.name])?;
            for (port, _) in link.ends() {
                self.nodes.get_mut(&port.node).unwrap().disconnected(port);
            }
            self.links.remove(&name);
            println!("disconnect {name}");
        }
        self.nodes.retain(|id, node| {
            if node.behavior.matches(id, graph) {
                return true;
            }
            let _ = fs::remove_file(format!("{STATE}/{id}.pid"));
            println!("remove node={id}");
            false
        });
        for id in graph.ids() {
            if !self.nodes.contains_key(id) {
                self.nodes
                    .insert(id.clone(), RunningNode::create(id, graph)?);
            }
        }
        for (name, link) in &graph.links {
            if !self.links.contains_key(name) {
                self.connect(link, graph)?;
                self.links.insert(name.clone(), link.clone());
                println!("connect {name} {} <-> {}", link.a.node, link.b.node);
            }
        }
        for (id, node) in &mut self.nodes {
            node.configure(id, graph)?;
        }
        Ok(())
    }

    fn on_ready(&mut self, graph: &Topology, test: bool) -> Result<()> {
        self.deliveries.reconcile(graph)?;
        let mut lab = ReadyLab {
            graph,
            test,
            nodes: &self.nodes,
            deliveries: &mut self.deliveries,
        };
        for (id, node) in &self.nodes {
            node.behavior.on_ready(id, &mut lab)?;
        }
        Ok(())
    }

    fn healthy(&mut self) -> Result<()> {
        for node in self.nodes.values_mut() {
            node.ns.healthy()?;
            node.behavior.healthy()?;
        }
        Ok(())
    }
}

pub fn run(test: bool) -> Result<()> {
    let mut live = Live {
        deliveries: Deliveries::load()?,
        ..Live::default()
    };
    let mut current = None;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    runtime.block_on(async {
        let mut stop = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
        let mut previous_error = String::new();
        loop {
            live.healthy()?;
            let result = (|| -> Result<()> {
                let graph = desired()?;
                if current.as_ref() != Some(&graph) {
                    if let Err(e) = live.sync(&graph) {
                        if let Some(old) = &current {
                            live.sync(old)?;
                        }
                        return Err(e);
                    }
                    // Retry an interrupted delivery even when the next edit restores the old graph.
                    current = None;
                    live.on_ready(&graph, test)?;
                    save(&format!("{STATE}/applied.json"), &graph)?;
                    fs::write(format!("{STATE}/active"), super::boot_id()?)?;
                    println!(
                        "lab ready nodes={} links={}",
                        graph.ids().count(),
                        graph.links.len()
                    );
                    current = Some(graph);
                }
                Ok(())
            })();
            if test {
                return result;
            }
            match result {
                Err(err) => {
                    let message = err.to_string();
                    if previous_error != message {
                        eprintln!("apply failed: {message}");
                        previous_error = message;
                    }
                }
                Ok(()) => previous_error.clear(),
            }
            tokio::select! {
                _=stop.recv()=>return Ok(()),
                _=tokio::signal::ctrl_c()=>return Ok(()),
                _=tokio::time::sleep(Duration::from_millis(350))=>{}
            }
        }
    })
}
