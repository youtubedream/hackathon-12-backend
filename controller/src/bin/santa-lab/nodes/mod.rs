//! Per-node behavior. The lab owns namespaces and wires across node boundaries.
pub(crate) mod api;
pub(crate) mod child;
#[cfg(target_os = "linux")]
mod router;

#[cfg(target_os = "linux")]
use crate::{Result, runtime::Namespace};
#[cfg(target_os = "linux")]
use santa_controller::topology::{InterfaceSpec, Topology};
#[cfg(target_os = "linux")]
use std::collections::BTreeMap;

#[cfg(target_os = "linux")]
pub(crate) struct RunningNode {
    // Drop supervised processes before releasing the namespace.
    pub behavior: Box<dyn Node>,
    pub ns: Namespace,
}

#[cfg(target_os = "linux")]
impl RunningNode {
    pub fn create(id: &str, graph: &Topology) -> Result<Self> {
        let behavior: Box<dyn Node> = if graph.children.contains_key(id) {
            Box::new(child::Child)
        } else if graph.apis.contains_key(id) {
            Box::<api::Api>::default()
        } else if graph.routers.contains_key(id) {
            Box::<router::Router>::default()
        } else {
            return Err(format!("unknown node {id}").into());
        };
        Ok(Self {
            behavior,
            ns: Namespace::create(id)?,
        })
    }
}

/// All nodes finish configuration before any node initiates traffic.
/// Removing a node drops its owned resources, including any running server.
#[cfg(target_os = "linux")]
pub(crate) trait Node {
    fn matches(&self, id: &str, graph: &Topology) -> bool;

    fn connected(&self, ns: &Namespace, peer: &InterfaceSpec) -> Result<()> {
        ns.ip(&[
            "route",
            "replace",
            "default",
            "via",
            &peer.address.to_string(),
        ])
    }

    fn disconnected(&mut self, _port: &InterfaceSpec, _peer: &InterfaceSpec) {}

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
