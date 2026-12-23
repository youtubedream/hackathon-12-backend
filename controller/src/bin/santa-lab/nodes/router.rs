use super::{InterfaceSpec, Node, ReadyLab, Topology};
use crate::{
    Result,
    runtime::{BIN, Namespace, checked},
};
use santa_controller::equipment::Equipment;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Router {
    forwarding: BTreeMap<String, bool>,
    kind: Option<Equipment>,
}

impl Router {
    pub fn new(kind: Option<Equipment>) -> Self {
        Self {
            kind,
            ..Default::default()
        }
    }
}

fn set_forwarding(ns: &Namespace, port: &str, enabled: bool) -> Result<()> {
    let mode = if enabled { "forward" } else { "block" };
    checked(ns.command(BIN).args([mode, port]))
}

impl Node for Router {
    fn matches(&self, id: &str, graph: &Topology) -> bool {
        graph.is_router(id) && graph.equipment.get(id).copied() == self.kind
    }

    fn disconnected(&mut self, port: &InterfaceSpec) {
        self.forwarding.remove(&port.name);
    }

    fn configure(&mut self, id: &str, ns: &Namespace, graph: &Topology) -> Result<()> {
        let enabled = graph.forwarding(id);
        for (port, _) in graph.neighbors(id) {
            if self.forwarding.get(&port.name) != Some(&enabled) {
                set_forwarding(ns, &port.name, enabled)?;
                self.forwarding.insert(port.name.clone(), enabled);
            }
        }

        Ok(())
    }
}

// The one-shot smoke test temporarily disables forwarding before sending a letter.
pub(super) fn test_forwarding(lab: &ReadyLab<'_>, enabled: bool) -> Result<()> {
    for id in lab.graph.ids() {
        if lab.graph.forwarding(id) {
            for (port, _) in lab.graph.neighbors(id) {
                set_forwarding(&lab.nodes[id].ns, &port.name, enabled)?;
            }
        }
    }
    Ok(())
}
