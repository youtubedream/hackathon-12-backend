use k8s_openapi::api::{core::v1::Pod, networking::v1::NetworkPolicy};
use kube::{CustomResource, Resource, ResourceExt, api::ObjectMeta};
use santa_controller::topology::Topology;
use schemars::JsonSchema;
pub const GRAPH: &str = "network.santa.dev/topology";
use serde::{Deserialize, Serialize};
use serde_json::json;

pub const MANAGED: &str = "app.kubernetes.io/managed-by=santa-controller";
pub(crate) const LAB: &str = "network.santa.dev/lab";

#[derive(CustomResource, Clone, Debug, Deserialize, Serialize, JsonSchema)]
#[kube(
    group = "network.santa.dev",
    version = "v1alpha1",
    kind = "NetworkLab",
    plural = "networklabs",
    namespaced,
    status = "LabStatus"
)]
pub struct NetworkLabSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology: Option<Topology>,
}

#[derive(Clone, Debug, Deserialize, Serialize, JsonSchema, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LabStatus {
    pub phase: String,
    pub message: String,
}

impl LabStatus {
    pub fn new(phase: &str, message: impl Into<String>) -> Self {
        Self {
            phase: phase.into(),
            message: message.into(),
        }
    }
}

pub struct Lab {
    pub topology: Option<Topology>,
    owner: k8s_openapi::apimachinery::pkg::apis::meta::v1::OwnerReference,
}

impl Lab {
    pub fn from_resource(resource: &NetworkLab) -> Option<Self> {
        let mut owner = resource.controller_owner_ref(&())?;
        // Let the garbage collector remove dependants without finalizer permissions.
        owner.block_owner_deletion = Some(false);
        Some(Self {
            owner,
            topology: resource.spec.topology.clone(),
        })
    }

    fn metadata(&self, suffix: &str) -> ObjectMeta {
        ObjectMeta {
            name: Some(format!("lab-{}-{suffix}", self.owner.uid)),
            owner_references: Some(vec![self.owner.clone()]),
            labels: Some(
                [
                    (
                        "app.kubernetes.io/managed-by".into(),
                        "santa-controller".into(),
                    ),
                    (LAB.into(), self.owner.uid.clone()),
                ]
                .into(),
            ),
            ..Default::default()
        }
    }

    pub fn owns(&self, meta: &ObjectMeta) -> bool {
        meta.owner_references.iter().flatten().any(|owner| {
            owner.controller == Some(true)
                && owner.uid == self.owner.uid
                && owner.kind == self.owner.kind
                && owner.name == self.owner.name
                && owner.api_version == self.owner.api_version
        })
    }

    pub fn isolated_policy(&self) -> NetworkPolicy {
        serde_json::from_value(json!({
            "metadata": self.metadata("isolated"),
            "spec": {
                "podSelector": {"matchLabels": {(LAB): self.owner.uid}},
                "policyTypes": ["Ingress", "Egress"]
            }
        }))
        .expect("fixed network policy")
    }

    pub fn legacy_name(&self, suffix: &str) -> String {
        format!("lab-{}-{suffix}", self.owner.uid)
    }

    pub fn pod(&self, image: &str) -> Pod {
        let mut meta = self.metadata("lab");
        meta.annotations = Some(
            [(
                GRAPH.to_string(),
                serde_json::to_string(&self.topology).unwrap(),
            )]
            .into(),
        );
        meta.labels
            .get_or_insert_default()
            .insert("app.kubernetes.io/name".into(), "santa-lab".into());
        serde_json::from_value(json!({
            "metadata": meta,
            "spec": {
                "automountServiceAccountToken": false,
                "enableServiceLinks": false,
                // Run in a user namespace so container root and the capabilities
                // below map to an unprivileged UID on the node.
                "hostUsers": false,
                "restartPolicy": "Always",
                "terminationGracePeriodSeconds": 5,
                "securityContext": {"seccompProfile": {"type": "RuntimeDefault"}},
                "volumes": [{"name": "state", "emptyDir": {"sizeLimit": "16Mi"}},
                {"name":"desired","downwardAPI":{"items":[{"path":"topology.json","fieldRef":{"fieldPath":format!("metadata.annotations['{GRAPH}']")}}]}}],
                "containers": [{
                    "name": "lab", "image": image, "imagePullPolicy": "IfNotPresent",
                    "command": ["/usr/local/bin/santa-lab"], "args": ["run"],
                    "resources": {
                        "requests": {"cpu": "10m", "memory": "24Mi"},
                        "limits": {"cpu": "300m", "memory": "96Mi"}
                    },
                    "securityContext": {
                        "runAsUser": 0, "runAsGroup": 0, "privileged": false,
                        "allowPrivilegeEscalation": false, "readOnlyRootFilesystem": true,
                        "capabilities": {
                            "drop": ["ALL"],
                            "add": ["SYS_ADMIN", "NET_ADMIN", "NET_RAW", "SETUID", "SETGID"]
                        }
                    },
                    "volumeMounts": [{"name": "state", "mountPath": "/run/santa"},{"name":"desired","mountPath":"/etc/santa","readOnly":true}],
                    "readinessProbe": {
                        "exec": {"command": ["/usr/local/bin/santa-lab", "ready"]},
                        "periodSeconds": 3, "timeoutSeconds": 2, "failureThreshold": 1
                    }
                }]
            }
        }))
        .expect("fixed netns lab pod")
    }
}

pub fn needs_replacement(current: &Pod, desired: &Pod) -> bool {
    if matches!(
        current.status.as_ref().and_then(|s| s.phase.as_deref()),
        Some("Failed" | "Succeeded")
    ) {
        return true;
    }
    let target = &desired.spec.as_ref().unwrap().containers[0];
    if current.spec.as_ref().and_then(|s| s.host_users) != desired.spec.as_ref().unwrap().host_users
    {
        return true;
    }
    let actual = current
        .spec
        .as_ref()
        .and_then(|s| s.containers.iter().find(|c| c.name == target.name));
    actual.is_none_or(|c| {
        !c.volume_mounts
            .iter()
            .flatten()
            .any(|v| v.name == "desired")
            || c.image != target.image
            || c.command != target.command
            || c.args != target.args
            || c.security_context != target.security_context
    }) || desired
        .labels()
        .iter()
        .any(|(k, v)| current.labels().get(k) != Some(v))
}
