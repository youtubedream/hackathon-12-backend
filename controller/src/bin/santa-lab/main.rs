#[cfg(target_os = "linux")]
mod forward;
mod http;
#[cfg(target_os = "linux")]
mod lab;
mod nodes;
#[cfg(target_os = "linux")]
mod runtime;

use santa_controller::topology::Topology;
use std::{env, fs, io};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const STATE: &str = "/run/santa";

// PID 1's start time changes on a container restart, while emptyDir persists.
fn boot_id() -> io::Result<String> {
    let stat = fs::read_to_string("/proc/1/stat")?;
    stat.rsplit_once(')')
        .and_then(|(_, rest)| rest.split_whitespace().nth(19))
        .map(String::from)
        .ok_or_else(|| io::Error::other("missing PID 1 start time"))
}

fn desired() -> Result<Topology> {
    let file = std::path::Path::new("/etc/santa/topology.json");
    if file.try_exists()? {
        let raw = fs::read_to_string(file)?;
        if let Some(t) = serde_json::from_str::<Option<Topology>>(&raw)? {
            t.validate()?;
            return Ok(t);
        }
    }
    Ok(Topology::demo()?)
}

fn applied() -> Result<Topology> {
    Ok(Topology::read(
        &std::path::Path::new(STATE).join("applied.json"),
    )?)
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let mode = args.next();
    let mut next = || args.next().ok_or("missing internal argument");
    match mode.as_deref() {
        Some("schema") => println!(
            "{}",
            serde_json::to_string_pretty(&schemars::schema_for!(Topology))?
        ),
        Some("topology") => {
            let graph = if std::path::Path::new(STATE).join("applied.json").exists() {
                applied()?
            } else {
                desired()?
            };
            println!("{}", serde_json::to_string_pretty(&graph)?);
        }
        #[cfg(target_os = "linux")]
        Some("run") => return lab::run(false),
        #[cfg(target_os = "linux")]
        Some("test") => return lab::run(true),
        #[cfg(target_os = "linux")]
        Some(mode @ ("forward" | "block")) => forward::set(&next()?, mode == "forward")?,
        Some("api") => return nodes::api::serve(next()?.parse()?),
        Some("dns") => return nodes::dns::serve(serde_json::from_str(&next()?)?),
        Some("child") => {
            let mut dst: std::net::SocketAddr = next()?.parse()?;
            let wish = next()?;
            if let Some(server) = args.next() {
                let name = args.next().ok_or("missing DNS name")?;
                let ip = nodes::dns::resolve(server.parse()?, &name)?;
                if dst.ip() != ip {
                    return Err("DNS answer does not match the configured API".into());
                }
                dst.set_ip(ip.into());
            }
            return nodes::child::send(dst, &wish);
        }
        Some("expect-blocked") => return nodes::child::expect_blocked(next()?.parse()?),
        Some("ready") => {
            if desired()? != applied()?
                || fs::read_to_string(format!("{STATE}/active"))? != boot_id()?
            {
                return Err("topology pending".into());
            }
        }
        _ => return Err("usage: santa-lab schema | topology | run | ready | test".into()),
    }
    Ok(())
}
