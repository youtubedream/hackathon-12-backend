//! One authenticated Hono request per invocation. Only typed JSON reaches the editor.
use crate::{
    delete_params,
    edit::NewNode,
    resources::{NetworkLab, NetworkLabSpec},
};
use kube::{Api, Client, ResourceExt, api::PostParams};
use santa_controller::topology::Topology;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{env, io};

const PLAYER: &str = "network.santa.dev/player";

#[derive(Deserialize)]
#[serde(
    tag = "op",
    content = "data",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Request {
    Create {
        topology: Option<Topology>,
    },
    Show,
    Delete,
    AddNode(NewNode),
    RemoveNode(String),
    Connect {
        id: String,
        a: String,
        b: String,
    },
    Disconnect(String),
    Replace {
        resource_version: String,
        topology: Topology,
    },
}

type Failure = (u16, String);
type Response = Result<(u16, Value), Failure>;

fn invalid(message: impl ToString) -> Failure {
    (422, message.to_string())
}

fn kube_error(e: kube::Error) -> Failure {
    if let kube::Error::Api(status) = &e {
        match status.code {
            404 => return (404, "lab not found".into()),
            409 => {
                return (
                    409,
                    "lab already exists or changed, refresh and retry".into(),
                );
            }
            422 => return invalid("invalid lab"),
            _ => {}
        }
    }
    eprintln!("NetworkLab request failed: {e}");
    (503, "lab service unavailable".into())
}

fn view(lab: NetworkLab, code: u16) -> Response {
    Ok((
        code,
        json!({
            "name": lab.name_any(),
            "resourceVersion": lab.metadata.resource_version,
            "topology": lab.spec.topology,
            "controllerStatus": lab.status,
        }),
    ))
}

async fn handle(api: &Api<NetworkLab>, player: &str, req: Request) -> Response {
    let name = format!("player-{player}");
    if let Request::Create { topology } = req {
        let graph = match topology {
            Some(graph) => graph,
            None => Topology::demo().map_err(|_| (503, "demo unavailable".into()))?,
        };
        graph.validate().map_err(invalid)?;
        let mut lab = NetworkLab::new(
            &name,
            NetworkLabSpec {
                topology: Some(graph),
            },
        );
        lab.labels_mut().insert(PLAYER.into(), player.into());
        return view(
            api.create(&PostParams::default(), &lab)
                .await
                .map_err(kube_error)?,
            201,
        );
    }

    let mut lab = api.get(&name).await.map_err(kube_error)?;
    if lab.labels().get(PLAYER).map(String::as_str) != Some(player) {
        return Err((404, "lab not found".into()));
    }
    if lab.metadata.deletion_timestamp.is_some() {
        return Err((409, "lab is being deleted".into()));
    }
    let graph = lab
        .spec
        .topology
        .as_mut()
        .ok_or_else(|| invalid("missing topology"))?;
    match req {
        Request::Show => return view(lab, 200),
        Request::Delete => {
            let params =
                delete_params(&lab.metadata).map_err(|_| (503, "missing lab UID".into()))?;
            api.delete(&name, &params).await.map_err(kube_error)?;
            return Ok((202, json!({"name":name,"deleting":true})));
        }
        Request::AddNode(node) => node.add(graph).map_err(invalid)?,
        Request::RemoveNode(id) => graph.remove_node(&id).map_err(invalid)?,
        Request::Connect { id, a, b } => graph.connect(&id, &a, &b).map_err(invalid)?,
        Request::Disconnect(id) => {
            graph
                .links
                .remove(&id)
                .ok_or_else(|| invalid("unknown link"))?;
        }
        Request::Replace {
            resource_version,
            topology,
        } => {
            if lab.metadata.resource_version.as_ref() != Some(&resource_version) {
                return Err((409, "stale resourceVersion".into()));
            }
            *graph = topology;
        }
        Request::Create { .. } => unreachable!(),
    }
    graph.validate().map_err(invalid)?;
    // Preserve resourceVersion so simultaneous edits cannot overwrite each other.
    let mut updated = api
        .replace(&name, &PostParams::default(), &lab)
        .await
        .map_err(kube_error)?;
    // The previous controller status does not confirm that this edit was applied.
    updated.status = None;
    view(updated, 200)
}

pub async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let player = env::args().nth(2).ok_or("missing player")?;
    let namespace = env::var("LAB_NAMESPACE")?;
    if namespace.is_empty()
        || player.is_empty()
        || player.len() > 48
        || !player
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        || player.starts_with('-')
        || player.ends_with('-')
    {
        return Err("invalid lab configuration".into());
    }
    let result = match serde_json::from_reader::<_, Request>(io::stdin().lock()) {
        Ok(req) => {
            let client = Client::try_default().await?;
            handle(&Api::namespaced(client, &namespace), &player, req).await
        }
        Err(_) => Err((400, "invalid request format".into())),
    };
    let (status, body) = result.unwrap_or_else(|(code, error)| (code, json!({"error":error})));
    println!("{}", json!({"status":status, "body":body}));
    Ok(())
}
