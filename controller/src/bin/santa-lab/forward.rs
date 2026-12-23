//! Set IPv4 forwarding per router interface. Containers normally have a
//! read-only /proc/sys, so use RTM_NEWLINK instead of writing sysctls.
use std::{
    ffi::CString,
    fs::File,
    io::{self, Read, Write},
    os::fd::FromRawFd,
};

const IFLA_AF_SPEC: u16 = 26;
const IFLA_INET_CONF: u16 = 1;
const IPV4_DEVCONF_FORWARDING: u16 = 1;

fn attribute(kind: u16, value: &[u8]) -> Vec<u8> {
    let mut bytes = ((4 + value.len()) as u16).to_ne_bytes().to_vec();
    bytes.extend(kind.to_ne_bytes());
    bytes.extend(value);
    bytes
}

pub fn set(interface: &str, enabled: bool) -> io::Result<()> {
    let name = CString::new(interface)?;
    // SAFETY: name is NUL-terminated and lives until the call returns.
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        return Err(io::Error::last_os_error());
    }
    let forwarding = attribute(IPV4_DEVCONF_FORWARDING, &u32::from(enabled).to_ne_bytes());
    let conf = attribute(IFLA_INET_CONF, &forwarding);
    let ipv4 = attribute(libc::AF_INET as u16, &conf);
    let attrs = attribute(IFLA_AF_SPEC, &ipv4);

    // nlmsghdr and ifinfomsg are 16 bytes each, in native byte order.
    let mut msg = vec![0u8; 32];
    msg[..4].copy_from_slice(&(32 + attrs.len() as u32).to_ne_bytes());
    msg[4..6].copy_from_slice(&libc::RTM_NEWLINK.to_ne_bytes());
    msg[6..8].copy_from_slice(&((libc::NLM_F_REQUEST | libc::NLM_F_ACK) as u16).to_ne_bytes());
    msg[8..12].copy_from_slice(&1u32.to_ne_bytes());
    msg[20..24].copy_from_slice(&index.to_ne_bytes());
    msg.extend(attrs);

    // SAFETY: a successful socket call returns a fresh, owned descriptor.
    let fd = unsafe {
        libc::socket(
            libc::AF_NETLINK,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            libc::NETLINK_ROUTE,
        )
    };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: ownership is transferred exactly once and File closes it on drop.
    let mut socket = unsafe { File::from_raw_fd(fd) };
    socket.write_all(&msg)?;
    let mut ack = [0; 4096];
    let size = socket.read(&mut ack)?;
    if size < 20 || u16::from_ne_bytes([ack[4], ack[5]]) != libc::NLMSG_ERROR as u16 {
        return Err(io::Error::other("expected a netlink ACK"));
    }
    let errno = i32::from_ne_bytes(ack[16..20].try_into().unwrap());
    if errno != 0 {
        return Err(io::Error::from_raw_os_error(-errno));
    }
    let path = format!("/proc/sys/net/ipv4/conf/{interface}/forwarding");
    if std::fs::read_to_string(path)?.trim() != if enabled { "1" } else { "0" } {
        return Err(io::Error::other("kernel did not apply forwarding setting"));
    }
    println!("router interface={interface} forwarding={enabled}");
    Ok(())
}
