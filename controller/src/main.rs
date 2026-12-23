mod api;
mod edit;
mod resources;
#[cfg(test)]
mod tests;

use futures::StreamExt;
use k8s_openapi::api::{core::v1::Pod, networking::v1::NetworkPolicy};
use kube::{
    Api, Client, CustomResourceExt, ResourceExt,
    api::{DeleteParams, Patch, PatchParams, PostParams, Preconditions},
    runtime::{Controller, controller::Action, watcher},
};
use resources::{Lab, LabStatus, MANAGED, NetworkLab, needs_replacement};
use serde_json::json;
use std::{env, sync::Arc, time::Duration};

struct Context {
    labs: Api<NetworkLab>,
    pods: Api<Pod>,
    policies: Api<NetworkPolicy>,
    image: String,
}

#[derive(Debug, thiserror::Error)]
enum Error {
    #[error(transparent)]
    Kube(#[from] kube::Error),
    #[error("Kubernetes object missing UID")]
    MissingUid,
}

fn delete_params(meta: &kube::api::ObjectMeta) -> Result<DeleteParams, Error> {
    Ok(DeleteParams {
        preconditions: Some(Preconditions {
            uid: Some(meta.uid.clone().ok_or(Error::MissingUid)?),
            resource_version: meta.resource_version.clone(),
        }),
        ..Default::default()
    })
}

// An existing NetworkLab can still own the old UDP-based topology on upgrade.
async fn remove_legacy(lab: &Lab, ctx: &Context) -> Result<bool, Error> {
    let mut pending = false;
    for suffix in ["child", "router", "api"] {
        let name = lab.legacy_name(suffix);
        if let Some(pod) = ctx.pods.get_opt(&name).await?
            && lab.owns(&pod.metadata)
        {
            if pod.metadata.deletion_timestamp.is_none() {
                ctx.pods
                    .delete(&name, &delete_params(&pod.metadata)?)
                    .await?;
            }
            pending = true;
        }
    }
    if pending {
        return Ok(true);
    }
    for suffix in ["endpoints", "router"] {
        let name = lab.legacy_name(suffix);
        if let Some(policy) = ctx.policies.get_opt(&name).await?
            && lab.owns(&policy.metadata)
        {
            if policy.metadata.deletion_timestamp.is_none() {
                ctx.policies
                    .delete(&name, &delete_params(&policy.metadata)?)
                    .await?;
            }
            pending = true;
        }
    }
    Ok(pending)
}

async fn ensure_lab(lab: &Lab, ctx: &Context) -> Result<LabStatus, Error> {
    if let Some(graph) = &lab.topology
        && let Err(error) = graph.validate()
    {
        return Ok(LabStatus::new("Invalid", error));
    }
    let mut policy = lab.isolated_policy();
    let name = policy.name_any();
    match ctx.policies.get_opt(&name).await? {
        None => {
            ctx.policies.create(&PostParams::default(), &policy).await?;
        }
        Some(existing) if !lab.owns(&existing.metadata) => {
            return Ok(LabStatus::new(
                "Conflict",
                format!("NetworkPolicy {name} belongs to another owner"),
            ));
        }
        Some(existing) if existing.metadata.deletion_timestamp.is_some() => {
            return Ok(LabStatus::new(
                "Provisioning",
                format!("Waiting for deletion of {name}"),
            ));
        }
        Some(existing) if existing.spec != policy.spec => {
            policy.metadata.resource_version = existing.metadata.resource_version;
            ctx.policies
                .replace(&name, &PostParams::default(), &policy)
                .await?;
        }
        Some(_) => {}
    }
    if remove_legacy(lab, ctx).await? {
        return Ok(LabStatus::new(
            "Provisioning",
            "Removing previous lab topology",
        ));
    }
    let desired = lab.pod(&ctx.image);
    let name = desired.name_any();
    let pod = match ctx.pods.get_opt(&name).await? {
        None => ctx.pods.create(&PostParams::default(), &desired).await?,
        Some(pod) if !lab.owns(&pod.metadata) => {
            return Ok(LabStatus::new(
                "Conflict",
                format!("Pod {name} belongs to another owner"),
            ));
        }
        Some(pod) if pod.metadata.deletion_timestamp.is_some() => {
            return Ok(LabStatus::new(
                "Provisioning",
                format!("Waiting for deletion of {name}"),
            ));
        }
        Some(pod) if needs_replacement(&pod, &desired) => {
            ctx.pods
                .delete(&name, &delete_params(&pod.metadata)?)
                .await?;
            return Ok(LabStatus::new("Provisioning", format!("Replacing {name}")));
        }
        Some(pod)
            if pod.annotations().get(resources::GRAPH)
                != desired.annotations().get(resources::GRAPH) =>
        {
            // Only the projected annotation changes. Never replace the Pod for a graph edit.
            let patch = json!({"metadata":{
                "resourceVersion":pod.metadata.resource_version,
                "annotations":{(resources::GRAPH):desired.annotations()[resources::GRAPH]}
            }});
            ctx.pods
                .patch(&name, &PatchParams::default(), &Patch::Merge(&patch))
                .await?;
            return Ok(LabStatus::new(
                "Provisioning",
                "Updated the projected topology",
            ));
        }
        Some(pod) => pod,
    };
    let ready = pod
        .status
        .as_ref()
        .and_then(|s| s.conditions.as_ref())
        .is_some_and(|cs| cs.iter().any(|c| c.type_ == "Ready" && c.status == "True"));
    Ok(if ready {
        LabStatus::new("Ready", "Lab agent ready")
    } else {
        LabStatus::new(
            "Provisioning",
            format!("Waiting for {name} to apply the topology"),
        )
    })
}

async fn reconcile(resource: Arc<NetworkLab>, ctx: Arc<Context>) -> Result<Action, Error> {
    if resource.metadata.deletion_timestamp.is_some() {
        return Ok(Action::await_change());
    }
    let lab = Lab::from_resource(&resource).ok_or(Error::MissingUid)?;
    let status = ensure_lab(&lab, &ctx).await?;
    if resource.status.as_ref() != Some(&status) {
        let patch = json!({
            "metadata": {"resourceVersion": resource.metadata.resource_version},
            "status": status
        });
        let updated = ctx
            .labs
            .patch_status(
                &resource.name_any(),
                &PatchParams::default(),
                &Patch::Merge(&patch),
            )
            .await;
        // A Pod event may arrive before the watch observes our previous status patch.
        if matches!(&updated, Err(kube::Error::Api(response)) if response.code == 409) {
            return Ok(Action::requeue(Duration::from_millis(250)));
        }
        updated?;
        println!(
            "{} {} {}",
            resource.name_any(),
            status.phase,
            status.message
        );
    }
    let delay = if status.phase == "Provisioning" {
        5
    } else {
        60
    };
    Ok(Action::requeue(Duration::from_secs(delay)))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    match env::args().nth(1).as_deref() {
        Some("request") => return api::run().await,
        Some("lab" | "file") => return edit::run(env::args().skip(1).collect()).await,
        Some("crd") => {
            println!("{}", serde_json::to_string_pretty(&NetworkLab::crd())?);
            return Ok(());
        }
        None | Some("run") => {}
        _ => {
            return Err(
                "usage: santa-controller [run|crd|lab NAME COMMAND|file PATH COMMAND]".into(),
            );
        }
    }
    let namespace = env::var("LAB_NAMESPACE")?;
    let image = env::var("LAB_IMAGE")?;
    if namespace.trim().is_empty() || image.trim().is_empty() {
        return Err("LAB_NAMESPACE and LAB_IMAGE must be set".into());
    }
    let client = Client::try_default().await?;
    let ctx = Arc::new(Context {
        labs: Api::namespaced(client.clone(), &namespace),
        pods: Api::namespaced(client.clone(), &namespace),
        policies: Api::namespaced(client, &namespace),
        image,
    });
    println!("Watching NetworkLabs in {namespace}");
    Controller::new(ctx.labs.clone(), watcher::Config::default())
        .owns(ctx.pods.clone(), watcher::Config::default().labels(MANAGED))
        .owns(
            ctx.policies.clone(),
            watcher::Config::default().labels(MANAGED),
        )
        .shutdown_on_signal()
        .run(
            reconcile,
            |_, _, _| Action::requeue(Duration::from_secs(10)),
            ctx,
        )
        .for_each(|result| async move {
            if let Err(error) = result {
                eprintln!("Controller error: {error:?}");
            }
        })
        .await;
    Ok(())
}
