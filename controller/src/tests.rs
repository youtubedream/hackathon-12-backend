use super::*;
use http::{Method, Request, Response};
use kube::client::Body;
use resources::NetworkLabSpec;
use serde_json::Value;
use std::{collections::HashMap, convert::Infallible, sync::Mutex};
use tower::service_fn;

const NS: &str = "training";
const PODS: &str = "/api/v1/namespaces/training/pods";
const POLICIES: &str = "/apis/networking.k8s.io/v1/namespaces/training/networkpolicies";

#[derive(Default)]
struct MockApi {
    objects: HashMap<String, Value>,
    changes: Vec<String>,
    ready: bool,
    conflict_once: bool,
}

impl MockApi {
    // Emulate only the Kubernetes endpoints used by reconcile. No kubeconfig needed.
    fn handle(&mut self, method: Method, path: &str, mut data: Value) -> Response<Body> {
        assert!(path.contains("/namespaces/training/"));
        let mut code = 200;
        let result = match method {
            Method::GET => self.objects.get(path).cloned().unwrap_or_else(|| {
                code = 404;
                json!({"kind":"Status","apiVersion":"v1","status":"Failure","message":"not found","reason":"NotFound","code":404})
            }),
            Method::POST => {
                let name = data["metadata"]["name"].as_str().unwrap().to_owned();
                let key = format!("{path}/{name}");
                data["metadata"]["uid"] = json!(format!("resource-{}", self.changes.len()));
                data["metadata"]["resourceVersion"] = json!("1");
                if path == PODS && self.ready {
                    assert_eq!(data["spec"]["containers"][0]["name"], "lab");
                    data["status"] = json!({"phase":"Running","conditions":[{"type":"Ready","status":"True"}]});
                }
                self.changes.push(key.clone());
                assert!(self.objects.insert(key, data.clone()).is_none());
                data
            }
            Method::DELETE => {
                let previous = self.objects.remove(path).unwrap();
                assert_eq!(data["preconditions"]["uid"], previous["metadata"]["uid"]);
                self.changes.push(format!("delete {path}"));
                previous
            }
            Method::PUT => {
                assert_eq!(data["metadata"]["resourceVersion"], self.objects[path]["metadata"]["resourceVersion"]);
                self.objects.insert(path.into(), data.clone());
                self.changes.push(format!("replace {path}"));
                data
            }
            Method::PATCH if path == LAB_POD => {
                let pod = self.objects.get_mut(path).unwrap();
                assert_eq!(data["metadata"]["resourceVersion"],pod["metadata"]["resourceVersion"]);
                assert!(data.get("spec").is_none());
                pod["metadata"]["annotations"] = data["metadata"]["annotations"].clone();
                self.changes.push("patch lab".into());
                pod.clone()
            }
            Method::PATCH => {
                assert_eq!(path, "/apis/network.santa.dev/v1alpha1/namespaces/training/networklabs/christmas/status");
                if std::mem::take(&mut self.conflict_once) {
                    return Response::builder().status(409).header("content-type", "application/json")
                        .body(Body::from(serde_json::to_vec(&json!({
                            "kind":"Status", "apiVersion":"v1", "status":"Failure",
                            "reason":"Conflict", "message":"stale version", "code":409
                        })).unwrap())).unwrap();
                }
                let mut obj = serde_json::to_value(example()).unwrap();
                obj["status"] = data["status"].clone();
                self.changes.push(format!("status {}", obj["status"]["phase"]));
                obj
            }
            _ => panic!("unexpected {method} {path}"),
        };
        Response::builder()
            .status(code)
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&result).unwrap()))
            .unwrap()
    }
}

fn fixture(ready: bool) -> (Arc<Context>, Arc<Mutex<MockApi>>) {
    let server = Arc::new(Mutex::new(MockApi {
        ready,
        ..Default::default()
    }));
    let state = server.clone();
    let service = service_fn(move |request: Request<Body>| {
        let state = state.clone();
        async move {
            let (head, body) = request.into_parts();
            let bytes = body.collect_bytes().await.unwrap();
            let data = if bytes.is_empty() {
                Value::Null
            } else {
                serde_json::from_slice(&bytes).unwrap()
            };
            let result = state
                .lock()
                .unwrap()
                .handle(head.method, head.uri.path(), data);
            Ok::<_, Infallible>(result)
        }
    });
    let client = Client::new(service, NS);
    let ctx = Context {
        labs: Api::namespaced(client.clone(), NS),
        pods: Api::namespaced(client.clone(), NS),
        policies: Api::namespaced(client, NS),
        image: "demo:1".into(),
    };
    (Arc::new(ctx), server)
}

fn example() -> NetworkLab {
    let mut resource = NetworkLab::new("christmas", NetworkLabSpec { topology: None });
    resource.metadata.uid = Some("abc".into());
    resource.metadata.namespace = Some(NS.into());
    resource.metadata.resource_version = Some("1".into());
    resource
}

const LAB_POD: &str = "/api/v1/namespaces/training/pods/lab-abc-lab";
const POLICY: &str =
    "/apis/networking.k8s.io/v1/namespaces/training/networkpolicies/lab-abc-isolated";

#[tokio::test]
async fn creates_one_isolated_pod_without_waiting_for_a_pod_ip() {
    let (ctx, state) = fixture(false);
    let lab = Lab::from_resource(&example()).unwrap();
    let pending = ensure_lab(&lab, &ctx).await.unwrap();
    assert_eq!(pending.phase, "Provisioning");
    let state = state.lock().unwrap();
    assert_eq!(state.changes, [POLICY, LAB_POD]);
    let policy = &state.objects[POLICY]["spec"];
    assert_eq!(policy["policyTypes"], json!(["Ingress", "Egress"]));
    assert_eq!(
        policy["podSelector"]["matchLabels"]["network.santa.dev/lab"],
        "abc"
    );
    assert!(policy.get("egress").is_none() && policy.get("ingress").is_none());
    let pod = &state.objects[LAB_POD];
    assert_eq!(pod["metadata"]["ownerReferences"][0]["uid"], "abc");
    let spec = &pod["spec"];
    assert_eq!(spec["automountServiceAccountToken"], false);
    assert!(spec.get("hostNetwork").is_none() && spec.get("hostPID").is_none());
    assert_eq!(spec["hostUsers"], false);
    assert_eq!(spec["containers"].as_array().unwrap().len(), 1);
    let lab = &spec["containers"][0];
    assert_eq!(lab["command"], json!(["/usr/local/bin/santa-lab"]));
    assert_eq!(lab["args"], json!(["run"]));
    assert_eq!(lab["securityContext"]["privileged"], false);
    assert_eq!(lab["securityContext"]["readOnlyRootFilesystem"], true);
    assert_eq!(
        lab["readinessProbe"]["exec"]["command"],
        json!(["/usr/local/bin/santa-lab", "ready"])
    );
}

#[tokio::test]
async fn ready_status_is_not_rewritten() {
    let (ctx, state) = fixture(true);
    let mut item = example();
    reconcile(Arc::new(item.clone()), ctx.clone())
        .await
        .unwrap();
    item.status = Some(LabStatus::new("Ready", "Lab agent ready"));
    reconcile(Arc::new(item), ctx).await.unwrap();
    assert_eq!(
        state.lock().unwrap().changes,
        [POLICY, LAB_POD, "status \"Ready\""]
    );
}

#[tokio::test]
async fn repairs_isolation_policy_and_replaces_only_the_failed_lab() {
    let (ctx, state) = fixture(true);
    let lab = Lab::from_resource(&example()).unwrap();
    ensure_lab(&lab, &ctx).await.unwrap();
    {
        let mut state = state.lock().unwrap();
        state.objects.get_mut(POLICY).unwrap()["spec"]["egress"] = json!([{}]);
        state.objects.get_mut(LAB_POD).unwrap()["status"]["conditions"][0]["status"] =
            json!("False");
    }
    assert_eq!(ensure_lab(&lab, &ctx).await.unwrap().phase, "Provisioning");
    state.lock().unwrap().objects.get_mut(LAB_POD).unwrap()["status"]["phase"] = json!("Failed");
    assert_eq!(ensure_lab(&lab, &ctx).await.unwrap().phase, "Provisioning");
    assert_eq!(ensure_lab(&lab, &ctx).await.unwrap().phase, "Ready");
    assert_eq!(
        state.lock().unwrap().changes[2..],
        [
            format!("replace {POLICY}"),
            format!("delete {LAB_POD}"),
            LAB_POD.into(),
        ]
    );
}

#[tokio::test]
async fn leaves_unrelated_pods_and_deleting_labs_alone() {
    let (ctx, state) = fixture(true);
    let mut item = example();
    let lab = Lab::from_resource(&item).unwrap();
    ensure_lab(&lab, &ctx).await.unwrap();
    state.lock().unwrap().objects.get_mut(LAB_POD).unwrap()["metadata"]["ownerReferences"][0]["uid"] =
        json!("other");
    assert_eq!(ensure_lab(&lab, &ctx).await.unwrap().phase, "Conflict");
    item.metadata.deletion_timestamp =
        Some(serde_json::from_value(json!("2026-12-22T00:00:00Z")).unwrap());
    reconcile(Arc::new(item), ctx).await.unwrap();
    assert_eq!(state.lock().unwrap().changes.len(), 2);
}

#[tokio::test]
async fn upgrades_only_the_previous_topology_owned_by_this_lab() {
    let (ctx, state) = fixture(true);
    let lab = Lab::from_resource(&example()).unwrap();
    let unrelated = format!("{PODS}/lab-abc-api");
    {
        let mut state = state.lock().unwrap();
        for (kind, suffix) in [
            (PODS, "api"),
            (PODS, "router"),
            (PODS, "child"),
            (POLICIES, "router"),
            (POLICIES, "endpoints"),
        ] {
            let mut obj = if kind == PODS {
                json!(lab.pod("previous"))
            } else {
                json!(lab.isolated_policy())
            };
            obj["metadata"]["name"] = json!(format!("lab-abc-{suffix}"));
            obj["metadata"]["uid"] = json!(format!("old-{suffix}"));
            state
                .objects
                .insert(format!("{kind}/lab-abc-{suffix}"), obj);
        }
        state.objects.get_mut(&unrelated).unwrap()["metadata"]["ownerReferences"][0]["uid"] =
            json!("foreign");
    }
    assert_eq!(ensure_lab(&lab, &ctx).await.unwrap().phase, "Provisioning");
    assert_eq!(ensure_lab(&lab, &ctx).await.unwrap().phase, "Provisioning");
    assert_eq!(ensure_lab(&lab, &ctx).await.unwrap().phase, "Ready");
    let state = state.lock().unwrap();
    assert_eq!(state.objects.len(), 3);
    assert!(state.objects.contains_key(&unrelated));
    assert!(state.objects.contains_key(LAB_POD) && state.objects.contains_key(POLICY));
}

#[test]
fn manifest_matches_the_rust_crd() {
    let manifest: Value = serde_json::from_str(include_str!("../deploy/crd.json")).unwrap();
    assert_eq!(manifest, serde_json::to_value(NetworkLab::crd()).unwrap());
}

#[tokio::test]
async fn stale_status_is_retried_without_recreating_the_lab() {
    let (ctx, state) = fixture(true);
    state.lock().unwrap().conflict_once = true;
    let action = reconcile(Arc::new(example()), ctx.clone()).await.unwrap();
    assert_eq!(action, Action::requeue(Duration::from_millis(250)));
    reconcile(Arc::new(example()), ctx).await.unwrap();
    assert_eq!(state.lock().unwrap().changes.len(), 3);
}

#[tokio::test]
async fn runtime_edit_patches_only_the_annotation() {
    let (ctx, state) = fixture(true);
    let mut lab = Lab::from_resource(&example()).unwrap();
    ensure_lab(&lab, &ctx).await.unwrap();
    lab.topology = Some(Default::default());
    ensure_lab(&lab, &ctx).await.unwrap();
    ensure_lab(&lab, &ctx).await.unwrap();
    assert_eq!(
        state.lock().unwrap().changes,
        [POLICY, LAB_POD, "patch lab"]
    );
}

#[test]
fn replaces_a_lab_pod_that_runs_in_the_host_user_namespace() {
    let lab = Lab::from_resource(&example()).unwrap();
    let desired = lab.pod("demo:1");
    assert!(!resources::needs_replacement(&desired, &desired));

    let mut legacy = desired.clone();
    legacy.spec.as_mut().unwrap().host_users = None;
    assert!(resources::needs_replacement(&legacy, &desired));
}
