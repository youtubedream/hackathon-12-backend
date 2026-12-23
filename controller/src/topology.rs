use crate::equipment::Equipment;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    net::Ipv4Addr,
    path::Path,
};

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Topology {
    pub children: BTreeMap<String, ChildConfig>,
    pub routers: BTreeMap<String, RouterConfig>,
    pub apis: BTreeMap<String, ApiConfig>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub equipment: BTreeMap<String, Equipment>,
    pub links: BTreeMap<String, Link>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChildConfig {
    pub target: String,
    #[schemars(length(min = 1, max = 64))]
    pub wish: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RouterConfig {
    pub ipv4_forwarding: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ApiConfig {
    #[schemars(with = "i32", range(min = 1024, max = 65535))]
    pub listen_port: u16,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InterfaceSpec {
    pub node: String,
    pub name: String,
    pub address: Ipv4Addr,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Link {
    pub a: InterfaceSpec,
    pub b: InterfaceSpec,
    #[schemars(with = "i32", range(min = 1, max = 30))]
    pub prefix_length: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HostRoute {
    pub interface: String,
    pub via: Option<Ipv4Addr>,
}

#[derive(Clone, Copy)]
struct PathHop<'a> {
    port: &'a InterfaceSpec,
    gateway: Ipv4Addr,
    distance: usize,
    bridged: bool,
}

impl Link {
    pub fn ends(&self) -> [(&InterfaceSpec, &InterfaceSpec); 2] {
        [(&self.a, &self.b), (&self.b, &self.a)]
    }

    fn overlaps(&self, other: &Link) -> bool {
        let mask = u32::MAX << (32 - self.prefix_length.min(other.prefix_length));
        u32::from(self.a.address) & mask == u32::from(other.a.address) & mask
    }
}

fn valid(name: &str, max: usize) -> bool {
    name.len() <= max
        && name.as_bytes().first().is_some_and(u8::is_ascii_lowercase)
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_'))
}

impl Topology {
    pub fn read(path: &Path) -> Result<Self, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let graph: Self = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        graph.validate()?;
        Ok(graph)
    }

    pub fn demo() -> Result<Self, String> {
        let image = Path::new("/opt/santa/default.json");
        if image.exists() {
            Self::read(image)
        } else {
            Self::read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("src/topology.json"))
        }
    }

    pub fn ids(&self) -> impl Iterator<Item = &String> {
        self.children
            .keys()
            .chain(self.routers.keys())
            .chain(self.apis.keys())
            .chain(self.equipment.keys())
    }

    pub fn validate(&self) -> Result<(), String> {
        let mut ids = BTreeSet::new();
        for id in self.ids() {
            if !valid(id, 31) || !ids.insert(id) {
                return Err(format!("invalid or duplicate node {id}"));
            }
        }
        if ids.len() > 64 || self.links.len() > 128 {
            return Err("lab limit: 64 nodes, 128 links".into());
        }
        for (id, child) in &self.children {
            // The target may temporarily be absent while editing a lab.
            if !valid(&child.target, 31)
                || child.wish.contains('\0')
                || !(1..=64).contains(&child.wish.chars().count())
                || (ids.contains(&child.target) && !self.apis.contains_key(&child.target))
            {
                return Err(format!("invalid target or wish for {id}"));
            }
        }
        if self.apis.values().any(|api| api.listen_port < 1024) {
            return Err("invalid API port".into());
        }
        let mut ports = BTreeSet::new();
        let mut hosts = BTreeSet::new();
        let mut nets: Vec<&Link> = Vec::new();
        for (id, link) in &self.links {
            if !valid(id, 31)
                || !(1..=30).contains(&link.prefix_length)
                || link.a.node == link.b.node
                || link.a.address == link.b.address
                || nets.iter().any(|l| link.overlaps(l))
            {
                return Err(format!("invalid or overlapping link {id}"));
            }
            let host_mask = u32::MAX >> link.prefix_length;
            for (nic, peer) in link.ends() {
                let ip = u32::from(nic.address);
                if !ids.contains(&nic.node)
                    || !valid(&nic.name, 15)
                    || matches!(nic.name.as_str(), "lo" | "all" | "default")
                    || !ports.insert((&nic.node, &nic.name))
                    || (self.bridge(&nic.node).is_some() && nic.name == "br0")
                    || ((self.children.contains_key(&nic.node)
                        || self.apis.contains_key(&nic.node))
                        && !hosts.insert(&nic.node))
                {
                    return Err(format!(
                        "invalid node or occupied interface {} on {id}",
                        nic.node
                    ));
                }
                if !nic.address.is_private()
                    || ip & host_mask == 0
                    || ip & host_mask == host_mask
                    || ip & !host_mask != u32::from(peer.address) & !host_mask
                {
                    return Err(format!("invalid subnet or host address on {id}"));
                }
            }
            nets.push(link);
        }
        self.validate_equipment()
    }

    pub fn neighbors<'a>(
        &'a self,
        id: &'a str,
    ) -> impl Iterator<Item = (&'a InterfaceSpec, &'a InterfaceSpec)> {
        self.links
            .values()
            .flat_map(Link::ends)
            .filter(move |(nic, _)| nic.node == id)
    }

    // Walk the transparent part of each LAN before taking one IP hop.
    // Return the real IP neighbor, never a reserved bridge-port address.
    fn adjacent<'a>(&'a self, id: &'a str) -> Vec<(&'a InterfaceSpec, &'a InterfaceSpec, bool)> {
        let mut peers = Vec::new();
        for (port, first) in self.neighbors(id) {
            let mut stack = vec![(id, first)];
            let mut seen = BTreeSet::new();
            while let Some((previous, incoming)) = stack.pop() {
                let Some(kind) = self.bridge(&incoming.node) else {
                    peers.push((port, incoming, first != incoming));
                    continue;
                };
                if !seen.insert(&incoming.node) {
                    continue;
                }
                for (out, next) in self.neighbors(&incoming.node) {
                    if out != incoming
                        && !(kind.subscriber(self, previous) && kind.subscriber(self, &next.node))
                    {
                        stack.push((&incoming.node, next));
                    }
                }
            }
        }
        peers
    }

    fn paths<'a>(&'a self, source: &'a str) -> BTreeMap<String, PathHop<'a>> {
        let mut paths = BTreeMap::new();
        let mut queue = VecDeque::from([(source, None::<PathHop>)]);
        while let Some((node, first)) = queue.pop_front() {
            for (port, next, bridged) in self.adjacent(node) {
                if next.node == source || paths.contains_key(&next.node) {
                    continue;
                }
                let hop = match first {
                    None => PathHop {
                        port,
                        gateway: next.address,
                        distance: 1,
                        bridged,
                    },
                    Some(hop) => PathHop {
                        distance: hop.distance + 1,
                        ..hop
                    },
                };
                paths.insert(next.node.clone(), hop);
                if self.forwarding(&next.node) {
                    queue.push_back((&next.node, Some(hop)));
                }
            }
        }
        paths
    }

    pub fn hops(&self, source: &str) -> BTreeMap<String, (Ipv4Addr, usize)> {
        self.paths(source)
            .into_iter()
            .map(|(id, hop)| (id, (hop.gateway, hop.distance)))
            .collect()
    }

    // Direct physical links keep their connected subnet and host default route.
    // On shared Ethernet, use /32 routes with explicit on-link neighbors so
    // adding a subscriber never renumbers other subscribers or the router.
    pub fn host_routes(&self, source: &str) -> BTreeMap<Ipv4Addr, HostRoute> {
        let mut result = BTreeMap::new();
        for (id, hop) in self.paths(source) {
            let (destination, via) = if hop.distance == 1 {
                if !hop.bridged {
                    continue; // Linux already added the connected subnet.
                }
                // Include gateway addresses themselves (e.g. for ICMP and
                // reverse-path checks), not just hosts behind the gateway.
                (hop.gateway, None)
            } else {
                if self.is_router(&id) || (!hop.bridged && !self.is_router(source)) {
                    continue;
                }
                let Some((nic, _)) = self.neighbors(&id).next() else {
                    continue;
                };
                (nic.address, Some(hop.gateway))
            };
            result.insert(
                destination,
                HostRoute {
                    interface: hop.port.name.clone(),
                    via,
                },
            );
        }
        result
    }

    pub fn routes_for(&self, router: &str) -> BTreeMap<Ipv4Addr, Ipv4Addr> {
        self.host_routes(router)
            .into_iter()
            .filter_map(|(addr, route)| Some((addr, route.via?)))
            .collect()
    }

    pub fn routes(&self) -> BTreeMap<(String, Ipv4Addr), Ipv4Addr> {
        let mut result = BTreeMap::new();
        for router in self.ids().filter(|id| self.is_router(id)) {
            for (addr, via) in self.routes_for(router) {
                result.insert((router.clone(), addr), via);
            }
        }
        result
    }

    pub fn remove_node(&mut self, id: &str) -> Result<(), String> {
        if self.children.remove(id).is_none()
            && self.routers.remove(id).is_none()
            && self.apis.remove(id).is_none()
            && self.equipment.remove(id).is_none()
        {
            return Err(format!("unknown node {id}"));
        }
        self.links.retain(|_, l| l.a.node != id && l.b.node != id);
        Ok(())
    }

    pub fn connect(&mut self, id: &str, a: &str, b: &str) -> Result<(), String> {
        self.validate()?;
        if self.links.contains_key(id) {
            return Err(format!("duplicate link {id}"));
        }
        let port = |node: &str, ip: u32| InterfaceSpec {
            node: node.into(),
            address: ip.into(),
            name: (0..=128)
                .map(|i| format!("eth{i}"))
                .find(|name| !self.neighbors(node).any(|(nic, _)| nic.name == *name))
                .unwrap(),
        };
        for i in 0..=256 {
            let base = u32::from(Ipv4Addr::new(10, 80, 0, 0)) + 4 * i;
            let link = Link {
                a: port(a, base + 1),
                b: port(b, base + 2),
                prefix_length: 30,
            };
            if !self.links.values().any(|old| old.overlaps(&link)) {
                self.links.insert(id.into(), link);
                if let Err(err) = self.validate() {
                    self.links.remove(id);
                    return Err(err);
                }
                return Ok(());
            }
        }
        Err("no available /30 subnet in the automatic pool".into())
    }
}
