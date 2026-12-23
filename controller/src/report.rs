//! Per-delivery packet report. The lab agent captures a delivery at both ends
//! (next to the child and next to the API), turns the PCAP files into this
//! structure and prints it as one `report <json>` log line. The API reads those
//! lines back, so the lab pod needs no listening port and no exec access.
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;

/// The name of the log line prefix. Everything after it is one JSON document.
pub const LOG_PREFIX: &str = "report ";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PacketRecord {
    /// `to-child` was captured next to the child, `to-api` next to the server.
    pub capture: String,
    /// Seconds since the first packet of the delivery, in both captures.
    pub t: f64,
    pub src: String,
    pub sport: u16,
    pub dst: String,
    pub dport: u16,
    /// TCP flags in the order S F R P A U, for example `S`, `SA`, `PA`.
    pub flags: String,
    pub ttl: u8,
    /// IPv4 total length.
    pub length: u16,
    /// True when both the IPv4 header checksum and the TCP checksum verify.
    pub checksum_ok: bool,
    /// First line of an HTTP request or response, if the packet carries one.
    pub http: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeliveryReport {
    pub child: String,
    pub target: String,
    pub wish: String,
    pub child_address: String,
    pub api_address: String,
    pub port: u16,
    /// Routers between the child and the server (TTL decrements).
    pub hops: u64,
    pub packets: Vec<PacketRecord>,
}

struct Raw {
    nanos: u128,
    record: PacketRecord,
}

fn sum(data: &[u8], mut acc: u32) -> u32 {
    let mut chunks = data.chunks_exact(2);
    for pair in &mut chunks {
        acc += u32::from(u16::from_be_bytes([pair[0], pair[1]]));
    }
    if let [last] = chunks.remainder() {
        acc += u32::from(*last) << 8;
    }
    acc
}

fn folded(mut acc: u32) -> u16 {
    while acc > 0xffff {
        acc = (acc & 0xffff) + (acc >> 16);
    }
    acc as u16
}

fn http_line(payload: &[u8]) -> Option<String> {
    if !(payload.starts_with(b"POST ")
        || payload.starts_with(b"GET ")
        || payload.starts_with(b"HTTP/"))
    {
        return None;
    }
    let end = payload
        .iter()
        .position(|b| *b == b'\r' || *b == b'\n')
        .unwrap_or(payload.len())
        .min(80);
    Some(String::from_utf8_lossy(&payload[..end]).into_owned())
}

fn flags(bits: u8) -> String {
    [
        (0x02, 'S'),
        (0x01, 'F'),
        (0x04, 'R'),
        (0x08, 'P'),
        (0x10, 'A'),
        (0x20, 'U'),
    ]
    .iter()
    .filter(|(mask, _)| bits & mask != 0)
    .map(|(_, c)| *c)
    .collect()
}

/// Decode one Ethernet frame holding IPv4 and TCP. Other frames are skipped.
fn tcp_packet(capture: &str, frame: &[u8]) -> Option<PacketRecord> {
    if frame.len() < 14 || frame[12..14] != [0x08, 0x00] {
        return None;
    }
    let ip = &frame[14..];
    if ip.len() < 20 || ip[0] >> 4 != 4 || ip[9] != 6 {
        return None;
    }
    let header = usize::from(ip[0] & 0x0f) * 4;
    let total = usize::from(u16::from_be_bytes([ip[2], ip[3]]));
    if header < 20 || total < header || total > ip.len() {
        return None;
    }
    let ip = &ip[..total];
    let tcp = &ip[header..];
    if tcp.len() < 20 {
        return None;
    }
    let offset = usize::from(tcp[12] >> 4) * 4;
    if offset < 20 || offset > tcp.len() {
        return None;
    }
    let src = Ipv4Addr::new(ip[12], ip[13], ip[14], ip[15]);
    let dst = Ipv4Addr::new(ip[16], ip[17], ip[18], ip[19]);
    let mut pseudo = sum(&ip[12..20], 0);
    pseudo += 6 + tcp.len() as u32;
    let checksum_ok = folded(sum(&ip[..header], 0)) == 0xffff && folded(sum(tcp, pseudo)) == 0xffff;
    Some(PacketRecord {
        capture: capture.to_owned(),
        t: 0.0,
        src: src.to_string(),
        sport: u16::from_be_bytes([tcp[0], tcp[1]]),
        dst: dst.to_string(),
        dport: u16::from_be_bytes([tcp[2], tcp[3]]),
        flags: flags(tcp[13]),
        ttl: ip[8],
        length: total as u16,
        checksum_ok,
        http: http_line(&tcp[offset..]),
    })
}

fn parse(capture: &str, bytes: &[u8]) -> Result<Vec<Raw>, String> {
    if bytes.len() < 24 {
        return Err("short pcap header".into());
    }
    let magic = [bytes[0], bytes[1], bytes[2], bytes[3]];
    let (big, nano) = match u32::from_le_bytes(magic) {
        0xa1b2_c3d4 => (false, false),
        0xa1b2_3c4d => (false, true),
        0xd4c3_b2a1 => (true, false),
        0x4d3c_b2a1 => (true, true),
        _ => return Err("not a pcap file".into()),
    };
    let word = |at: usize| {
        let raw = [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
        if big {
            u32::from_be_bytes(raw)
        } else {
            u32::from_le_bytes(raw)
        }
    };
    if word(20) != 1 {
        return Err("expected an Ethernet capture".into());
    }
    let mut out = Vec::new();
    let mut at = 24;
    while at + 16 <= bytes.len() {
        let (secs, frac, included) = (word(at), word(at + 4), word(at + 8) as usize);
        let end = at + 16 + included;
        if end > bytes.len() {
            break; // a record cut off by the end of the file
        }
        if let Some(record) = tcp_packet(capture, &bytes[at + 16..end]) {
            let unit = if nano { 1 } else { 1_000 };
            out.push(Raw {
                nanos: u128::from(secs) * 1_000_000_000 + u128::from(frac) * unit,
                record,
            });
        }
        at = end;
    }
    Ok(out)
}

/// Meta data of one delivery, as known by the agent.
pub struct Delivery<'a> {
    pub child: &'a str,
    pub target: &'a str,
    pub wish: &'a str,
    pub child_address: Ipv4Addr,
    pub api_address: Ipv4Addr,
    pub port: u16,
    pub hops: u64,
}

/// Merge the two captures of one delivery into a single, time-ordered report.
pub fn build(
    meta: &Delivery<'_>,
    to_child: &[u8],
    to_api: &[u8],
) -> Result<DeliveryReport, String> {
    let mut all = parse("to-child", to_child)?;
    all.extend(parse("to-api", to_api)?);
    all.sort_by_key(|p| p.nanos);
    let first = all.first().map_or(0, |p| p.nanos);
    let packets = all
        .into_iter()
        .map(|mut p| {
            p.record.t = ((p.nanos - first) / 1_000) as f64 / 1_000_000.0;
            p.record
        })
        .collect();
    Ok(DeliveryReport {
        child: meta.child.to_owned(),
        target: meta.target.to_owned(),
        wish: meta.wish.to_owned(),
        child_address: meta.child_address.to_string(),
        api_address: meta.api_address.to_string(),
        port: meta.port,
        hops: meta.hops,
        packets,
    })
}

/// Latest report per child, from the text of a lab pod log.
pub fn from_log(log: &str) -> Vec<DeliveryReport> {
    let mut latest: Vec<DeliveryReport> = Vec::new();
    for line in log.lines() {
        let Some(json) = line.strip_prefix(LOG_PREFIX) else {
            continue;
        };
        if let Ok(report) = serde_json::from_str::<DeliveryReport>(json) {
            latest.retain(|old| old.child != report.child);
            latest.push(report);
        }
    }
    latest
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put16(v: &mut Vec<u8>, n: u16) {
        v.extend(n.to_be_bytes());
    }

    /// An Ethernet + IPv4 + TCP frame with valid checksums.
    fn frame(src: [u8; 4], dst: [u8; 4], ttl: u8, flag_bits: u8, payload: &[u8]) -> Vec<u8> {
        let mut tcp = Vec::new();
        put16(&mut tcp, 42424);
        put16(&mut tcp, 8080);
        tcp.extend([0, 0, 0, 1, 0, 0, 0, 0]);
        tcp.extend([0x50, flag_bits]);
        put16(&mut tcp, 64240);
        put16(&mut tcp, 0);
        put16(&mut tcp, 0);
        tcp.extend(payload);
        let mut pseudo = sum(&src, 0);
        pseudo = sum(&dst, pseudo) + 6 + tcp.len() as u32;
        let tcp_sum = !folded(sum(&tcp, pseudo));
        tcp[16..18].copy_from_slice(&tcp_sum.to_be_bytes());

        let mut ip = vec![0x45, 0];
        put16(&mut ip, (20 + tcp.len()) as u16);
        ip.extend([0, 0, 0x40, 0, ttl, 6, 0, 0]);
        ip.extend(src);
        ip.extend(dst);
        let ip_sum = !folded(sum(&ip, 0));
        ip[10..12].copy_from_slice(&ip_sum.to_be_bytes());

        let mut out = vec![0; 12];
        out.extend([0x08, 0x00]);
        out.extend(ip);
        out.extend(tcp);
        out
    }

    fn pcap(frames: &[(u32, u32, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend(0xa1b2_c3d4_u32.to_le_bytes());
        out.extend([2, 0, 4, 0]);
        out.extend([0; 8]);
        out.extend(65535_u32.to_le_bytes());
        out.extend(1_u32.to_le_bytes());
        for (secs, micros, data) in frames {
            out.extend(secs.to_le_bytes());
            out.extend(micros.to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend((data.len() as u32).to_le_bytes());
            out.extend(data);
        }
        out
    }

    const CHILD: [u8; 4] = [10, 80, 0, 22];
    const API: [u8; 4] = [192, 168, 1, 10];

    #[test]
    fn decodes_flags_ttl_checksums_and_http_lines() {
        let request = b"POST /letters HTTP/1.1\r\nHost: x\r\n\r\n{}";
        let bytes = pcap(&[
            (100, 10, frame(CHILD, API, 64, 0x02, b"")),
            (100, 250, frame(API, CHILD, 61, 0x12, b"")),
            (100, 900, frame(CHILD, API, 64, 0x18, request)),
        ]);
        let packets = parse("to-child", &bytes).unwrap();
        assert_eq!(packets.len(), 3);
        let syn = &packets[0].record;
        assert_eq!(
            (syn.flags.as_str(), syn.ttl, syn.checksum_ok),
            ("S", 64, true)
        );
        assert_eq!((syn.src.as_str(), syn.dport), ("10.80.0.22", 8080));
        assert_eq!(packets[1].record.flags, "SA");
        assert_eq!(packets[1].record.ttl, 61);
        assert_eq!(packets[2].record.flags, "PA");
        assert_eq!(
            packets[2].record.http.as_deref(),
            Some("POST /letters HTTP/1.1")
        );
    }

    #[test]
    fn detects_corrupted_checksums() {
        let mut data = frame(CHILD, API, 64, 0x02, b"");
        let last = data.len() - 1;
        data[last] ^= 0xff; // flips a TCP byte without fixing the checksum
        let bytes = pcap(&[(1, 0, data)]);
        assert!(!parse("to-api", &bytes).unwrap()[0].record.checksum_ok);
    }

    #[test]
    fn merges_both_captures_in_time_order() {
        let meta = Delivery {
            child: "hana",
            target: "api",
            wish: "puzzle",
            child_address: Ipv4Addr::new(10, 80, 0, 22),
            api_address: Ipv4Addr::new(192, 168, 1, 10),
            port: 8080,
            hops: 3,
        };
        let near_child = pcap(&[(5, 100, frame(CHILD, API, 64, 0x02, b""))]);
        let near_api = pcap(&[(5, 600, frame(CHILD, API, 61, 0x02, b""))]);
        let report = build(&meta, &near_child, &near_api).unwrap();
        assert_eq!(report.hops, 3);
        let seen: Vec<_> = report
            .packets
            .iter()
            .map(|p| (p.capture.as_str(), p.ttl, p.t))
            .collect();
        assert_eq!(seen, [("to-child", 64, 0.0), ("to-api", 61, 0.0005)]);
    }

    #[test]
    fn skips_non_tcp_frames_and_truncated_records() {
        let arp = vec![0; 12]
            .into_iter()
            .chain([0x08, 0x06, 0, 0])
            .collect::<Vec<u8>>();
        let mut bytes = pcap(&[(1, 0, arp), (1, 1, frame(CHILD, API, 64, 0x10, b""))]);
        assert_eq!(parse("to-child", &bytes).unwrap().len(), 1);
        bytes.truncate(bytes.len() - 5);
        assert!(parse("to-child", &bytes).unwrap().is_empty());
        assert!(parse("to-child", b"not a pcap at all, definitely longer").is_err());
    }

    #[test]
    fn keeps_the_latest_report_per_child_from_a_log() {
        let report = |child: &str, hops: u64| {
            let meta = Delivery {
                child,
                target: "api",
                wish: "w",
                child_address: Ipv4Addr::new(1, 1, 1, 1),
                api_address: Ipv4Addr::new(2, 2, 2, 2),
                port: 80,
                hops,
            };
            let empty = pcap(&[]);
            format!(
                "report {}",
                serde_json::to_string(&build(&meta, &empty, &empty).unwrap()).unwrap()
            )
        };
        let log = format!(
            "delivered child=a\n{}\nIP noise\n{}\nreport {{broken\n{}\n",
            report("a", 1),
            report("b", 2),
            report("a", 3)
        );
        let reports = from_log(&log);
        let seen: Vec<_> = reports.iter().map(|r| (r.child.as_str(), r.hops)).collect();
        assert_eq!(seen, [("b", 2), ("a", 3)]);
    }
}
