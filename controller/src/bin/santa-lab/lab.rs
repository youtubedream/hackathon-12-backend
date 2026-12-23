use super::{Result, STATE, desired};
use santa_controller::topology::{ChildConfig, Link, Topology};
use std::collections::BTreeMap;
use std::{
    fs, io,
    path::PathBuf,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const BIN: &str = "/usr/local/bin/santa-lab";

fn checked(command: &mut Command) -> Result<()> {
    let status = command.status()?;
    if !status.success() {
        return Err(format!("{command:?} exited with {status}").into());
    }
    Ok(())
}

struct Process(Child);

impl Process {
    fn alive(&mut self) -> Result<()> {
        if let Some(exit) = self.0.try_wait()? {
            return Err(format!("process {} exited with {exit}", self.0.id()).into());
        }
        Ok(())
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        if self.0.stdin.take().is_some() || self.0.kill().is_ok() {
            let _ = self.0.wait();
        }
    }
}

fn wait_for(label: &str, mut done: impl FnMut() -> Result<bool>) -> Result<()> {
    let start = Instant::now();
    while !done()? {
        if start.elapsed() >= Duration::from_secs(5) {
            return Err(format!("timeout waiting for {label}").into());
        }
        thread::sleep(Duration::from_millis(25));
    }
    Ok(())
}

struct Namespace {
    anchor: Process,
    pid: String,
}

impl Namespace {
    // A process keeps each namespace alive. No bind mounts or named host netns.
    fn create(name: &str) -> Result<Self> {
        let parent = fs::read_link("/proc/self/ns/net")?;
        let mut anchor = Process(
            Command::new("unshare")
                .args(["--net", "--", "sleep", "infinity"])
                .spawn()?,
        );
        let pid = anchor.0.id().to_string();
        let link = format!("/proc/{pid}/ns/net");
        wait_for(name, || {
            anchor.alive()?;
            Ok(fs::read_link(&link)? != parent)
        })?;
        let ns = fs::read_link(link)?;
        println!("node={name} pid={pid} netns={}", ns.display());
        fs::write(format!("{STATE}/{name}.pid"), &pid)?;
        let node = Self { anchor, pid };
        node.ip(&["link", "set", "lo", "up"])?;
        Ok(node)
    }

    fn command(&self, program: &str) -> Command {
        let mut cmd = Command::new("nsenter");
        cmd.args(["--target", &self.pid, "--net", "--no-fork", "--", program]);
        cmd
    }

    fn ip(&self, args: &[&str]) -> Result<()> {
        checked(self.command("ip").args(args))
    }

    fn application(&self, role: &str) -> Command {
        let mut cmd = self.command("setpriv");
        cmd.args([
            "--reuid=65532",
            "--regid=65532",
            "--clear-groups",
            "--no-new-privs",
            BIN,
            role,
        ]);
        cmd
    }
}

struct Capture {
    process: Process,
    path: PathBuf,
}

impl Capture {
    fn start(
        router: &Namespace,
        port: &str,
        dir: &std::path::Path,
        side: &str,
        filter: &str,
    ) -> Result<Self> {
        let path = dir.join(format!("{side}.pcap"));
        let file = fs::File::create(&path)?;
        let mut process = Process(
            router
                .command("tcpdump")
                .args([
                    "-Z",
                    "root",
                    "-n",
                    "-p",
                    "-i",
                    port,
                    "--immediate-mode",
                    "-U",
                    "-s",
                    "0",
                    "-w",
                    "-",
                    filter,
                ])
                .stdout(Stdio::from(file))
                .spawn()?,
        );
        wait_for("pcap header", || {
            process.alive()?;
            Ok(fs::metadata(&path)?.len() >= 24)
        })?;
        Ok(Self { process, path })
    }

    fn finish(mut self) -> Result<()> {
        self.process.alive()?;
        // SAFETY: this is the unreaped child created above, never a user-supplied PID.
        if unsafe { libc::kill(self.process.0.id() as i32, libc::SIGINT) } != 0 {
            return Err(io::Error::last_os_error().into());
        }
        wait_for("tcpdump exit", || Ok(self.process.0.try_wait()?.is_some()))?;
        if !self.process.0.wait()?.success() {
            return Err("tcpdump failed".into());
        }
        let output = Command::new("tcpdump")
            .args(["-nn", "-A", "-r"])
            .arg(&self.path)
            .output()?;
        let decoded = String::from_utf8_lossy(&output.stdout);
        if !output.status.success()
            || !decoded.contains("POST /letters HTTP/1.1")
            || !decoded.contains("HTTP/1.1 200 OK")
        {
            return Err(format!("missing HTTP exchange in {}", self.path.display()).into());
        }
        println!(
            "capture={} bytes={}",
            self.path.display(),
            fs::metadata(&self.path)?.len()
        );
        checked(
            Command::new("tcpdump")
                .args(["-nn", "-t", "-r"])
                .arg(&self.path),
        )
    }
}

#[derive(Default)]
struct Live {
    spaces: BTreeMap<String, Namespace>,
    servers: BTreeMap<String, (u16, Process)>,
    links: BTreeMap<String, Link>,
    routes: BTreeMap<(String, std::net::Ipv4Addr), std::net::Ipv4Addr>,
    delivered: BTreeMap<String, ChildConfig>,
    forwarding: BTreeMap<(String, String), bool>,
}

fn save(path: &str, object: &impl serde::Serialize) -> Result<()> {
    let temp = format!("{path}.tmp");
    fs::write(&temp, serde_json::to_vec(object)?)?;
    fs::rename(temp, path)?;
    Ok(())
}

impl Live {
    fn connect(&self, graph: &Topology, link: &Link) -> Result<()> {
        let a = &self.spaces[&link.a.node];
        let b = &self.spaces[&link.b.node];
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
                let ns = &self.spaces[&port.node];
                let name = &port.name;
                checked(
                    ns.command("ethtool")
                        .args(["-K", name, "tx", "off"])
                        .stdout(Stdio::null()),
                )?;
                ns.ip(&[
                    "addr",
                    "add",
                    &format!("{}/{}", port.address, link.prefix_length),
                    "dev",
                    name,
                ])?;
                ns.ip(&["link", "set", name, "up"])?;
                if !graph.routers.contains_key(&port.node) {
                    ns.ip(&[
                        "route",
                        "replace",
                        "default",
                        "via",
                        &peer.address.to_string(),
                    ])?;
                }
            }
            Ok(())
        })();
        if result.is_err() {
            let _ = a.ip(&["link", "del", &link.a.name]);
        }
        result
    }

    fn forwarding(&mut self, graph: &Topology, enabled: bool) -> Result<()> {
        for (id, router) in &graph.routers {
            let mode = if enabled && router.ipv4_forwarding {
                "forward"
            } else {
                "block"
            };
            for (port, _) in graph.neighbors(id) {
                let key = (id.clone(), port.name.clone());
                let on = mode == "forward";
                if self.forwarding.get(&key) != Some(&on) {
                    checked(self.spaces[id].command(BIN).args([mode, &port.name]))?;
                    self.forwarding.insert(key, on);
                }
            }
        }
        Ok(())
    }

    fn sync(&mut self, graph: &Topology) -> Result<()> {
        let routes = graph.routes();
        let removed: Vec<_> = self
            .links
            .iter()
            .filter(|(k, l)| {
                graph.links.get(*k) != Some(*l)
                    || l.ends().iter().any(|(p, _)| {
                        self.forwarding
                            .contains_key(&(p.node.clone(), p.name.clone()))
                            != graph.routers.contains_key(&p.node)
                    })
            })
            .map(|(k, _)| k.clone())
            .collect();
        // Delete obsolete routes before their next hop disappears.
        for ((id, addr), via) in self.routes.clone() {
            let affected = removed.iter().any(|name| {
                self.links[name]
                    .ends()
                    .iter()
                    .any(|(p, q)| p.node == id && q.address == via)
            });
            let key = (id.clone(), addr);
            if affected || routes.get(&key) != Some(&via) {
                self.spaces[&id].ip(&["route", "del", &format!("{addr}/32")])?;
                self.routes.remove(&key);
            }
        }
        for name in removed {
            let port = &self.links[&name].a;
            self.spaces[&port.node].ip(&["link", "del", &port.name])?;
            for (p, _) in self.links[&name].ends() {
                self.forwarding.remove(&(p.node.clone(), p.name.clone()));
            }
            self.links.remove(&name);
            println!("disconnect {name}");
        }
        self.servers.retain(|id, (port, _)| {
            graph
                .apis
                .get(id)
                .is_some_and(|api| api.listen_port == *port)
        });
        self.spaces.retain(|id, _| {
            if graph.ids().any(|key| key == id) {
                return true;
            }
            let _ = fs::remove_file(format!("{STATE}/{id}.pid"));
            println!("remove node={id}");
            false
        });
        for id in graph.ids() {
            if !self.spaces.contains_key(id) {
                self.spaces.insert(id.clone(), Namespace::create(id)?);
            }
        }
        for (name, link) in &graph.links {
            if !self.links.contains_key(name) {
                self.connect(graph, link)?;
                self.links.insert(name.clone(), link.clone());
                println!("connect {name} {} <-> {}", link.a.node, link.b.node);
            }
        }
        self.forwarding(graph, true)?;
        for ((id, addr), via) in routes {
            let key = (id.clone(), addr);
            if self.routes.get(&key) != Some(&via) {
                self.spaces[&id].ip(&[
                    "route",
                    "replace",
                    &format!("{addr}/32"),
                    "via",
                    &via.to_string(),
                ])?;
                self.routes.insert(key, via);
            }
        }
        for (id, api) in &graph.apis {
            if self.servers.contains_key(id) {
                continue;
            }
            let ns = &self.spaces[id];
            let dest = format!("0.0.0.0:{}", api.listen_port);
            let mut server = Process(
                ns.application("api")
                    .arg(&dest)
                    .stdin(Stdio::piped())
                    .spawn()?,
            );
            wait_for("API listener", || {
                server.alive()?;
                let output = ns.command("ss").args(["-Hltn"]).output()?;
                Ok(output.status.success()
                    && String::from_utf8_lossy(&output.stdout)
                        .split_whitespace()
                        .any(|v| v == dest))
            })?;
            self.servers.insert(id.clone(), (api.listen_port, server));
        }
        Ok(())
    }

    fn deliver(&mut self, graph: &Topology, test: bool) -> Result<()> {
        let record = format!("{STATE}/delivered.json");
        for (id, old) in &self.delivered {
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
        self.delivered
            .retain(|id, c| graph.children.get(id) == Some(c));
        save(&record, &self.delivered)?;
        for (id, c) in &graph.children {
            if self.delivered.contains_key(id) {
                continue;
            }
            let Some((_, distance)) = graph.hops(id).get(&c.target).copied() else {
                println!("pending child={id} target={}", c.target);
                continue;
            };
            let (s, left) = graph.neighbors(id).next().unwrap();
            let (d, right) = graph.neighbors(&c.target).next().unwrap();
            let port = graph.apis[&c.target].listen_port;
            let dst = format!("{}:{port}", d.address);
            if test && distance > 1 {
                self.forwarding(graph, false)?;
                checked(self.spaces[id].application("expect-blocked").arg(&dst))?;
                self.forwarding(graph, true)?;
            }
            let (left, right) = if distance == 1 { (s, d) } else { (left, right) };
            let dir = PathBuf::from(format!("{STATE}/captures/{id}"));
            fs::create_dir_all(&dir)?;
            let filter = format!(
                "tcp port {port} and host {} and host {}",
                s.address, d.address
            );
            let ingress = Capture::start(
                &self.spaces[&left.node],
                &left.name,
                &dir,
                "to-child",
                &filter,
            )?;
            let egress = Capture::start(
                &self.spaces[&right.node],
                &right.name,
                &dir,
                "to-api",
                &filter,
            )?;
            checked(self.spaces[id].application("child").args([&dst, &c.wish]))?;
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
            self.delivered.insert(id.clone(), c.clone());
            save(&record, &self.delivered)?;
            println!("delivered child={id} target={}", c.target);
        }
        Ok(())
    }

    fn healthy(&mut self) -> Result<()> {
        for ns in self.spaces.values_mut() {
            ns.anchor.alive()?;
        }
        for (_, process) in self.servers.values_mut() {
            process.alive()?;
        }
        Ok(())
    }
}

pub fn run(test: bool) -> Result<()> {
    let mut live = Live::default();
    if let Ok(bytes) = fs::read(format!("{STATE}/delivered.json")) {
        live.delivered = serde_json::from_slice(&bytes)?;
    }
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
                    live.deliver(&graph, test)?;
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
