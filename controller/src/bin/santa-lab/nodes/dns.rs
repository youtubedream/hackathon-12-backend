//! Local, authoritative A records only. No recursive resolver or upstream traffic.
use crate::Result;
use std::{
    collections::BTreeMap,
    io::{self, Read},
    net::{Ipv4Addr, UdpSocket},
    time::Duration,
};

const PORT: u16 = 1053;
type Zone = BTreeMap<String, Ipv4Addr>;

#[cfg(target_os = "linux")]
use crate::runtime::{Namespace, Process, wait_for};

#[cfg(target_os = "linux")]
#[derive(Default)]
pub(super) struct Dns {
    listener: Option<(Zone, Process)>,
}

#[cfg(target_os = "linux")]
impl super::Node for Dns {
    fn matches(&self, id: &str, graph: &super::Topology) -> bool {
        graph.equipment.get(id) == Some(&santa_controller::equipment::Equipment::Dns)
    }

    fn configure(&mut self, _: &str, ns: &Namespace, graph: &super::Topology) -> Result<()> {
        let zone: Zone = graph
            .apis
            .keys()
            .filter_map(|id| Some((id.clone(), graph.neighbors(id).next()?.0.address)))
            .collect();
        if self.listener.as_ref().is_some_and(|(old, _)| *old == zone) {
            return Ok(());
        }
        self.listener = None;
        let mut server = Process(
            ns.application("dns")
                .arg(serde_json::to_string(&zone)?)
                .stdin(std::process::Stdio::piped())
                .spawn()?,
        );
        wait_for("DNS listener", || {
            server.alive()?;
            let output = ns.command("ss").args(["-Hlun"]).output()?;
            Ok(output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .any(|v| v == format!("0.0.0.0:{PORT}")))
        })?;
        self.listener = Some((zone, server));
        Ok(())
    }

    fn healthy(&mut self) -> Result<()> {
        if let Some((_, server)) = &mut self.listener {
            server.alive()?;
        }
        Ok(())
    }
}

// The lab uses a single uncompressed IN A question for <api-id>.santa.test.
fn query(name: &str, id: [u8; 2]) -> Vec<u8> {
    let mut packet = id.to_vec();
    packet.extend([1, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    packet.push(name.len() as u8);
    packet.extend(name.as_bytes());
    packet.extend(b"\x05santa\x04test\0\0\x01\0\x01");
    packet
}

fn answer(packet: &[u8], zone: &Zone) -> Option<Vec<u8>> {
    let len = usize::from(*packet.get(12)?);
    let name = std::str::from_utf8(packet.get(13..13 + len)?).ok()?;
    let mut reply = query(name, [packet[0], packet[1]]);
    if packet != reply {
        return None;
    }
    reply[2] = 0x85; // response, authoritative, recursion requested
    if let Some(addr) = zone.get(name) {
        reply[7] = 1;
        // Pointer to QNAME, A, IN, TTL 30 seconds, four address bytes.
        reply.extend([0xc0, 12, 0, 1, 0, 1, 0, 0, 0, 30, 0, 4]);
        reply.extend(addr.octets());
    } else {
        reply[3] = 3; // NXDOMAIN
    }
    Some(reply)
}

pub(crate) fn serve(zone: Zone) -> Result<()> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, PORT))?;
    std::thread::spawn(|| {
        let _ = io::stdin().read(&mut [0]);
        std::process::exit(0);
    });
    let mut buffer = [0; 512];
    loop {
        let (n, peer) = socket.recv_from(&mut buffer)?;
        if let Some(reply) = answer(&buffer[..n], &zone) {
            socket.send_to(&reply, peer)?;
        }
    }
}

pub(crate) fn resolve(server: Ipv4Addr, name: &str) -> Result<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    socket.connect((server, PORT))?;
    socket.set_read_timeout(Some(Duration::from_secs(2)))?;
    let request = query(name, (std::process::id() as u16).to_be_bytes());
    socket.send(&request)?;
    let mut buf = [0; 512];
    let n = socket.recv(&mut buf)?;
    if n != request.len() + 16 {
        return Err("missing DNS A record".into());
    }
    let ip = Ipv4Addr::new(buf[n - 4], buf[n - 3], buf[n - 2], buf[n - 1]);
    if answer(&request, &Zone::from([(name.to_owned(), ip)])).as_deref() != Some(&buf[..n]) {
        return Err("unexpected DNS reply".into());
    }
    println!("dns server={server} name={name}.santa.test address={ip}");
    Ok(ip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responds_only_to_local_a_questions() {
        let question = query("api", [42, 8]);
        let zone = Zone::from([("api".to_string(), Ipv4Addr::new(10, 80, 0, 1))]);
        let response = answer(&question, &zone).unwrap();
        assert_eq!(&response[..8], &[42, 8, 0x85, 0, 0, 1, 0, 1]);
        assert!(response.ends_with(&[0, 0, 0, 30, 0, 4, 10, 80, 0, 1]));
        assert_eq!(answer(&query("unknown", [0, 0]), &zone).unwrap()[3], 3);
        for len in 0..question.len() {
            assert!(answer(&question[..len], &zone).is_none());
        }
        assert!(answer(&response, &zone).is_none());
    }
}
