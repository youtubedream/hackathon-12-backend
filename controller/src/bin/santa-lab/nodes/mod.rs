//! Per-node behavior. The lab owns namespaces and wires across node boundaries.
pub(crate) mod api;
#[cfg(target_os = "linux")]
mod bridge;
pub(crate) mod child;
pub(crate) mod dns;
#[cfg(target_os = "linux")]
mod router;

#[cfg(target_os = "linux")]
use crate::{Result, runtime::Namespace};
#[cfg(target_os = "linux")]
use santa_controller::topology::{HostRoute, InterfaceSpec, Topology};
#[cfg(target_os = "linux")]
use std::{collections::BTreeMap, net::Ipv4Addr};

#[cfg(target_os = "linux")]
pub(crate) struct RunningNode {
    // Drop supervised processes before releasing the namespace.
    pub behavior: Box<dyn Node>,
    pub ns: Namespace,
    routes: BTreeMap<Ipv4Addr, HostRoute>,
}

#[cfg(target_os = "linux")]
impl RunningNode {
    pub fn create(id: &str, graph: &Topology) -> Result<Self> {
        let ns = Namespace::create(id)?;
        let behavior: Box<dyn Node> = if graph.children.contains_key(id) {
            Box::new(child::Child)
        } else if graph.apis.contains_key(id) {
            Box::<api::Api>::default()
        } else if graph.is_router(id) {
            Box::new(router::Router::new(graph.equipment.get(id).copied()))
        } else if let Some(kind) = graph.bridge(id) {
            Box::new(bridge::Bridge::create(&ns, kind)?)
        } else if graph.equipment.get(id) == Some(&santa_controller::equipment::Equipment::Dns) {
            Box::<dns::Dns>::default()
        } else {
            return Err(format!("unknown node {id}").into());
        };
        Ok(Self {
            behavior,
            ns,
            routes: BTreeMap::new(),
        })
    }

    pub fn disconnected(&mut self, port: &InterfaceSpec) {
        self.behavior.disconnected(port);
        // Deleting the veth also deletes every route using that device.
        self.routes.retain(|_, route| route.interface != port.name);
    }

    pub fn configure(&mut self, id: &str, graph: &Topology) -> Result<()> {
        self.behavior.configure(id, &self.ns, graph)?;
        if graph.bridge(id).is_some() {
            return Ok(());
        }
        let desired = graph.host_routes(id);
        for addr in self.routes.keys().copied().collect::<Vec<_>>() {
            if !desired.contains_key(&addr) {
                self.ns.ip(&["route", "del", &format!("{addr}/32")])?;
                self.routes.remove(&addr);
            }
        }
        for (addr, route) in desired {
            if self.routes.get(&addr) == Some(&route) {
                continue;
            }
            let dest = format!("{addr}/32");
            if let Some(via) = route.via {
                self.ns.ip(&[
                    "route",
                    "replace",
                    &dest,
                    "via",
                    &via.to_string(),
                    "dev",
                    &route.interface,
                    "onlink",
                ])?;
            } else {
                self.ns.ip(&[
                    "route",
                    "replace",
                    &dest,
                    "dev",
                    &route.interface,
                    "scope",
                    "link",
                ])?;
            }
            self.routes.insert(addr, route);
        }
        Ok(())
    }
}

/// All nodes finish configuration before any node initiates traffic.
/// Removing a node drops its owned resources, including any running server.
#[cfg(target_os = "linux")]
pub(crate) trait Node {
    fn matches(&self, id: &str, graph: &Topology) -> bool;

    fn connected(
        &self,
        ns: &Namespace,
        port: &InterfaceSpec,
        peer: &InterfaceSpec,
        graph: &Topology,
    ) -> Result<()> {
        if graph.is_router(&port.node) || graph.bridge(&peer.node).is_some() {
            return Ok(());
        }
        ns.ip(&[
            "route",
            "replace",
            "default",
            "via",
            &peer.address.to_string(),
        ])
    }

    fn disconnected(&mut self, _port: &InterfaceSpec) {}

    fn configure(&mut self, _id: &str, _ns: &Namespace, _graph: &Topology) -> Result<()> {
        Ok(())
    }

    fn on_ready(&self, _id: &str, _lab: &mut ReadyLab<'_>) -> Result<()> {
        Ok(())
    }

    fn healthy(&mut self) -> Result<()> {
        Ok(())
    }
}

#[cfg(target_os = "linux")]
pub(crate) struct ReadyLab<'a> {
    pub graph: &'a Topology,
    pub nodes: &'a BTreeMap<String, RunningNode>,
    pub deliveries: &'a mut child::Deliveries,
    pub test: bool,
}
