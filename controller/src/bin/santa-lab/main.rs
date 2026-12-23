#[cfg(target_os = "linux")]
mod forward;
mod http;
#[cfg(target_os = "linux")]
mod lab;

use santa_controller::topology::Topology;
use std::{
    env, fs,
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    time::Duration,
};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const STATE: &str = "/run/santa";

fn receive(
    stream: &mut TcpStream,
    mut handle: impl FnMut(&[u8]) -> io::Result<bool>,
) -> io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(3)))?;
    let mut data = [0; 2048];
    let mut size = 0;
    while size < data.len() {
        let n = stream.read(&mut data[size..])?;
        if n == 0 {
            break;
        }
        size += n;
        if handle(&data[..size])? {
            return Ok(());
        }
    }
    Err(io::Error::other("incomplete or oversized HTTP message"))
}

fn api(destination: SocketAddr) -> Result<()> {
    let listener = TcpListener::bind(destination)?;
    // The unprivileged server exits when its supervising agent closes the pipe.
    std::thread::spawn(|| {
        let _ = io::stdin().read(&mut [0u8; 1]);
        std::process::exit(0);
    });
    println!("api listening http://{destination}/letters");
    for incoming in listener.incoming() {
        let mut stream = incoming?;
        let mut response = None;
        let result = receive(&mut stream, |bytes| {
            response = http::reply(bytes);
            Ok(response.is_some())
        });
        match (result, response) {
            (Ok(()), Some(reply)) => {
                stream.set_write_timeout(Some(Duration::from_secs(3)))?;
                if let Err(err) = stream.write_all(&reply) {
                    eprintln!("api response: {err}");
                }
            }
            (Err(err), _) => eprintln!("api request: {err}"),
            _ => unreachable!(),
        }
    }
    Ok(())
}

fn deliver(destination: SocketAddr, wish: &str) -> Result<()> {
    let mut stream = TcpStream::connect_timeout(&destination, Duration::from_secs(3))?;
    stream.set_write_timeout(Some(Duration::from_secs(3)))?;
    println!(
        "child src={} dst={destination} request=\"POST /letters\" wish={wish:?}",
        stream.local_addr()?
    );
    stream.write_all(&http::letter(wish))?;
    receive(&mut stream, |data| match http::gift(data)? {
        None => Ok(false),
        Some(gift) if gift == wish => {
            println!("child status=200 gift={gift}");
            Ok(true)
        }
        Some(_) => Err(io::Error::other("unexpected gift")),
    })?;
    Ok(())
}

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
        Some("api") => return api(next()?.parse()?),
        Some("child") => return deliver(next()?.parse()?, &next()?),
        Some("expect-blocked") => {
            match TcpStream::connect_timeout(&next()?.parse()?, Duration::from_millis(600)) {
                Err(e) if e.kind() == io::ErrorKind::TimedOut => {
                    println!("child connection timed out with forwarding disabled")
                }
                _ => return Err("expected TCP timeout with forwarding disabled".into()),
            }
        }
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
