use super::{InterfaceSpec, Node, ReadyLab, Topology};
use crate::{
    Result,
    runtime::{BIN, Namespace, checked},
};
use std::{collections::BTreeMap, net::Ipv4Addr};

#[derive(Default)]
pub(super) struct Router {
    forwarding: BTreeMap<String, bool>,
    routes: BTreeMap<Ipv4Addr, Ipv4Addr>,
}

fn set_forwarding(ns: &Namespace, port: &str, enabled: bool) -> Result<()> {
    let mode = if enabled { "forward" } else { "block" };
    checked(ns.command(BIN).args([mode, port]))
}

impl Node for Router {
    fn matches(&self, id: &str, graph: &Topology) -> bool {
        graph.routers.contains_key(id)
    }

    fn connected(&self, _ns: &Namespace, _peer: &InterfaceSpec) -> Result<()> {
        // A router has no implicit default gateway.
        Ok(())
    }

    fn disconnected(&mut self, port: &InterfaceSpec, peer: &InterfaceSpec) {
        self.forwarding.remove(&port.name);
        // Linux removed the routes using this interface when the veth was deleted.
        self.routes.retain(|_, via| *via != peer.address);
    }

    fn configure(&mut self, id: &str, ns: &Namespace, graph: &Topology) -> Result<()> {
        let enabled = graph.routers[id].ipv4_forwarding;
        for (port, _) in graph.neighbors(id) {
            if self.forwarding.get(&port.name) != Some(&enabled) {
                set_forwarding(ns, &port.name, enabled)?;
                self.forwarding.insert(port.name.clone(), enabled);
            }
        }

        let desired = graph.routes_for(id);
        for addr in self.routes.keys().copied().collect::<Vec<_>>() {
            if !desired.contains_key(&addr) {
                ns.ip(&["route", "del", &format!("{addr}/32")])?;
                self.routes.remove(&addr);
            }
        }
        for (addr, via) in desired {
            if self.routes.get(&addr) != Some(&via) {
                ns.ip(&[
                    "route",
                    "replace",
                    &format!("{addr}/32"),
                    "via",
                    &via.to_string(),
                ])?;
                self.routes.insert(addr, via);
            }
        }
        Ok(())
    }
}

// The one-shot smoke test temporarily disables forwarding before sending a letter.
pub(super) fn test_forwarding(lab: &ReadyLab<'_>, enabled: bool) -> Result<()> {
    for (id, config) in &lab.graph.routers {
        if config.ipv4_forwarding {
            for (port, _) in lab.graph.neighbors(id) {
                set_forwarding(&lab.nodes[id].ns, &port.name, enabled)?;
            }
        }
    }
    Ok(())
}
