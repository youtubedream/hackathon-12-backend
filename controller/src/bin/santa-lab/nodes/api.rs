use crate::{Result, http};
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpListener},
    time::Duration,
};

#[cfg(target_os = "linux")]
use crate::runtime::{Namespace, Process, wait_for};

#[cfg(target_os = "linux")]
#[derive(Default)]
pub(super) struct Api {
    listener: Option<(u16, Process)>,
}

#[cfg(target_os = "linux")]
impl super::Node for Api {
    fn matches(&self, id: &str, graph: &super::Topology) -> bool {
        graph.apis.contains_key(id)
    }

    fn configure(&mut self, id: &str, ns: &Namespace, graph: &super::Topology) -> Result<()> {
        let port = graph.apis[id].listen_port;
        if self
            .listener
            .as_ref()
            .is_some_and(|(current, _)| *current == port)
        {
            return Ok(());
        }
        let dest = format!("0.0.0.0:{port}");
        let mut server = Process(
            ns.application("api")
                .arg(&dest)
                .stdin(std::process::Stdio::piped())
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
        self.listener = Some((port, server));
        Ok(())
    }

    fn healthy(&mut self) -> Result<()> {
        if let Some((_, server)) = &mut self.listener {
            server.alive()?;
        }
        Ok(())
    }
}

pub(crate) fn serve(destination: SocketAddr) -> Result<()> {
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
        let result = http::receive(&mut stream, |bytes| {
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
