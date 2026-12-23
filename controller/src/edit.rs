use crate::resources::NetworkLab;
use kube::{Api, Client, api::PostParams};
use santa_controller::topology::{ApiConfig, ChildConfig, RouterConfig, Topology};
use std::{env, fs, path::Path};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn edit(t: &mut Topology, args: &[String]) -> Result<()> {
    let parts: Vec<_> = args.iter().map(String::as_str).collect();
    if let ["add", _, id, ..] = parts.as_slice()
        && t.ids().any(|s| s == id)
    {
        return Err(format!("node {id} already exists").into());
    }
    const HELP: &str = "expected show | add child ID TARGET WISH | add router ID | add api ID PORT | remove ID | connect LINK A B | disconnect LINK | apply FILE";
    match parts.as_slice() {
        ["add", "child", id, target, wish] => {
            t.children.insert(
                id.to_string(),
                ChildConfig {
                    target: target.to_string(),
                    wish: wish.to_string(),
                },
            );
        }
        ["add", "router", id] => {
            t.routers.insert(
                id.to_string(),
                RouterConfig {
                    ipv4_forwarding: true,
                },
            );
        }
        ["add", "api", id, port] => {
            t.apis.insert(
                id.to_string(),
                ApiConfig {
                    listen_port: port.parse()?,
                },
            );
        }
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
