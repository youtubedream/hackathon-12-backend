use super::{InterfaceSpec, Node, Topology};
use crate::{
    Result,
    runtime::{Namespace, checked},
};
use santa_controller::equipment::Equipment;

pub(super) struct Bridge(Equipment);

impl Bridge {
    pub fn create(ns: &Namespace, kind: Equipment) -> Result<Self> {
        ns.ip(&["link", "add", "br0", "type", "bridge"])?;
        if kind == Equipment::Firewall {
            // Transparent rate limiting. Established sessions and DNS pass.
            checked(ns.command("nft").arg(
                "table bridge santa { chain guard { type filter hook forward priority 0; policy accept; \
                 ether type ip ip protocol tcp tcp flags & (syn | ack) == syn \
                 limit rate over 20/second burst 10 packets counter drop; }; }"
            ))?;
        }
        ns.ip(&["link", "set", "br0", "up"])?;
        Ok(Self(kind))
    }
}

impl Node for Bridge {
    fn matches(&self, id: &str, graph: &Topology) -> bool {
        graph.bridge(id) == Some(self.0)
    }

    fn connected(
        &self,
        ns: &Namespace,
        port: &InterfaceSpec,
        peer: &InterfaceSpec,
        graph: &Topology,
    ) -> Result<()> {
        ns.ip(&["link", "set", &port.name, "master", "br0"])?;
        if self.0.subscriber(graph, &peer.node) {
            ns.ip(&[
                "link",
                "set",
                &port.name,
                "type",
                "bridge_slave",
                "isolated",
                "on",
            ])?;
        }
        Ok(())
    }
}
