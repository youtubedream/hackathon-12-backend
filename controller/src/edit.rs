use crate::resources::NetworkLab;
use kube::{Api, Client, api::PostParams};
use santa_controller::equipment::Equipment;
use santa_controller::topology::{ApiConfig, ChildConfig, RouterConfig, Topology};
use serde::Deserialize;
use std::{env, fs, path::Path};

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub(crate) enum NewNode {
    Base(BaseNode),
    Device {
        id: String,
        #[serde(rename = "type")]
        kind: Equipment,
    },
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub(crate) enum BaseNode {
    Child {
        id: String,
        target: String,
        wish: String,
    },
    Router {
        id: String,
        #[serde(default = "forward_by_default")]
        ipv4_forwarding: bool,
    },
    Api {
        id: String,
        listen_port: u16,
    },
}

fn forward_by_default() -> bool {
    true
}

impl NewNode {
    pub fn add(self, graph: &mut Topology) -> Result<()> {
        let id = match &self {
            Self::Base(
                BaseNode::Child { id, .. } | BaseNode::Router { id, .. } | BaseNode::Api { id, .. },
            )
            | Self::Device { id, .. } => id,
        };
        if graph.ids().any(|key| key == id) {
            return Err(format!("node {id} already exists").into());
        }
        let node = match self {
            Self::Device { id, kind } => {
                graph.equipment.insert(id, kind);
                return Ok(());
            }
            Self::Base(node) => node,
        };
        match node {
            BaseNode::Child { id, target, wish } => {
                graph.children.insert(id, ChildConfig { target, wish });
            }
            BaseNode::Router {
                id,
                ipv4_forwarding,
            } => {
                graph.routers.insert(id, RouterConfig { ipv4_forwarding });
            }
            BaseNode::Api { id, listen_port } => {
                graph.apis.insert(id, ApiConfig { listen_port });
            }
        }
        Ok(())
    }
}

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn edit(t: &mut Topology, args: &[String]) -> Result<()> {
    let parts: Vec<_> = args.iter().map(String::as_str).collect();
    const HELP: &str = "expected show | add child ID TARGET WISH | add router ID | add api ID PORT | add switch|radio|firewall|dns|isp|olt|splitter|ix|transit ID | remove ID | connect LINK A B | disconnect LINK | apply FILE";
    match parts.as_slice() {
        ["add", "child", id, target, wish] => NewNode::Base(BaseNode::Child {
            id: id.to_string(),
            target: target.to_string(),
            wish: wish.to_string(),
        })
        .add(t)?,
        ["add", "router", id] => NewNode::Base(BaseNode::Router {
            id: id.to_string(),
            ipv4_forwarding: true,
        })
        .add(t)?,
        ["add", "api", id, port] => NewNode::Base(BaseNode::Api {
            id: id.to_string(),
            listen_port: port.parse()?,
        })
        .add(t)?,
        ["add", kind, id] => NewNode::Device {
            id: id.to_string(),
            kind: serde_json::from_value(serde_json::json!(kind)).map_err(|_| HELP)?,
        }
        .add(t)?,
        ["remove", id] => t.remove_node(id)?,
        ["connect", id, a, b] => t.connect(id, a, b)?,
        ["disconnect", id] => {
            t.links.remove(*id).ok_or("unknown link")?;
        }
        ["apply", path] => *t = Topology::read(Path::new(path))?,
        ["show"] => (),
        _ => return Err(HELP.into()),
    }
    t.validate()?;
    Ok(())
}

pub async fn run(args: Vec<String>) -> Result<()> {
    let [mode, name, cmd @ ..] = args.as_slice() else {
        return Err("expected lab NAME or file PATH, then a command".into());
    };
    let show = cmd.first().is_some_and(|s| s == "show");
    let topology = if mode == "file" {
        let path = Path::new(name);
        let mut t = if path.exists() {
            Topology::read(path)?
        } else if !show {
            Topology::default()
        } else {
            return Err("file not found".into());
        };
        edit(&mut t, cmd)?;
        if !show {
            let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
            let mut file = fs::File::create_new(&tmp)?;
            serde_json::to_writer_pretty(&mut file, &t)?;
            file.sync_all()?;
            fs::rename(tmp, path)?;
        }
        t
    } else {
        let ns = env::var("LAB_NAMESPACE")?;
        if ns.is_empty() {
            return Err("set LAB_NAMESPACE".into());
        }
        let api: Api<NetworkLab> = Api::namespaced(Client::try_default().await?, &ns);
        let mut lab = api.get(name).await?;
        let mut t = match lab.spec.topology.take() {
            Some(t) => t,
            None => Topology::demo()?,
        };
        edit(&mut t, cmd)?;
        if !show {
            lab.spec.topology = Some(t.clone());
            // The resourceVersion from GET guards against overwriting concurrent edits.
            api.replace(name, &PostParams::default(), &lab).await?;
        }
        t
    };
    println!("{}", serde_json::to_string_pretty(&topology)?);
    Ok(())
}
