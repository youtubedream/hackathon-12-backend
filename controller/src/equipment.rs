//! Active device kinds and base port counts from santa-network/equipment.js.
use crate::topology::Topology;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Equipment {
    Switch,
    Radio,
    Firewall,
    Dns,
    Isp,
    Olt,
    Splitter,
    Ix,
    Transit,
}

impl Equipment {
    pub fn is_bridge(self) -> bool {
        !matches!(self, Self::Isp | Self::Transit | Self::Dns)
    }

    fn ports(self) -> usize {
        match self {
            Self::Switch => 8,
            Self::Radio => 7,
            Self::Firewall => 2,
            Self::Dns => 1,
            Self::Isp | Self::Splitter => 9,
            Self::Olt => 10,
            Self::Ix | Self::Transit => 6,
        }
    }

    // Subscriber ports may talk to the uplink, not directly to one another.
    pub fn subscriber(self, graph: &Topology, peer: &str) -> bool {
        match self {
            Self::Radio => graph.children.contains_key(peer),
            Self::Splitter => graph.equipment.get(peer) != Some(&Self::Olt),
            Self::Olt => graph.equipment.get(peer) != Some(&Self::Isp),
            _ => false,
        }
    }

    // Both endpoints check the pair. E.g. an IX accepts only PoPs, while
    // the server side of a PoP must lead to a router before reaching an API.
    fn accepts(self, graph: &Topology, peer: &str) -> bool {
        use Equipment::*;
        let other = graph.equipment.get(peer).copied();
        let child = graph.children.contains_key(peer);
        match self {
            Ix | Transit => other == Some(Isp),
            Dns => graph.routers.contains_key(peer) || matches!(other, Some(Switch | Isp)),
            Splitter => child || matches!(other, Some(Olt | Radio)),
            Olt => child || matches!(other, Some(Isp | Splitter | Radio)),
            Radio => !graph.apis.contains_key(peer) && other != Some(Radio),
            Isp => !graph.apis.contains_key(peer) && other != Some(Firewall),
            Switch | Firewall => true,
        }
    }
}

impl Topology {
    pub fn bridge(&self, id: &str) -> Option<Equipment> {
        self.equipment.get(id).copied().filter(|e| e.is_bridge())
    }

    pub fn is_router(&self, id: &str) -> bool {
        self.routers.contains_key(id)
            || matches!(
                self.equipment.get(id),
                Some(Equipment::Isp | Equipment::Transit)
            )
    }

    pub fn forwarding(&self, id: &str) -> bool {
        self.routers
            .get(id)
            .map_or_else(|| self.is_router(id), |r| r.ipv4_forwarding)
    }

    pub(crate) fn validate_equipment(&self) -> Result<(), String> {
        for (id, &kind) in &self.equipment {
            let mut count = 0;
            let mut subscribers = 0;
            for (_, peer) in self.neighbors(id) {
                if !kind.accepts(self, &peer.node) {
                    return Err(format!("invalid connection {id} to {}", peer.node));
                }
                count += 1;
                subscribers += usize::from(kind.subscriber(self, &peer.node));
            }
            if count > kind.ports()
                || (matches!(kind, Equipment::Radio | Equipment::Splitter)
                    && (count - subscribers > 1 || subscribers >= kind.ports()))
            {
                return Err(format!("no available port on {id}"));
            }
        }

        // No spanning tree runs in the lab. Reject cycles even in islands
        // without a router, before creating any veth devices.
        let mut seen = BTreeSet::new();
        for root in self.equipment.keys() {
            if self.bridge(root).is_none() || !seen.insert(root) {
                continue;
            }
            let mut stack = vec![(root, None)];
            let mut server = false;
            let mut access = false;
            while let Some((node, incoming)) = stack.pop() {
                for (port, peer) in self.neighbors(node) {
                    if Some(port) == incoming {
                        continue;
                    }
                    if self.bridge(&peer.node).is_some() {
                        if !seen.insert(&peer.node) {
                            return Err(format!("bridge loop at {node}"));
                        }
                        stack.push((&peer.node, Some(peer)));
                    } else {
                        server |= self.apis.contains_key(&peer.node);
                        access |= self.children.contains_key(&peer.node)
                            || self.equipment.get(&peer.node) == Some(&Equipment::Isp);
                    }
                }
            }
            if server && access {
                return Err(format!(
                    "server LAN at {root} needs a router before subscriber access"
                ));
            }
        }
        Ok(())
    }
}
