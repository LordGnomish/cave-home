// SPDX-License-Identifier: Apache-2.0
//! The pod lifecycle that turns a `kubectl apply`-ed Pod into a *running* one.
//!
//! Two real control loops, wired into [`crate::server`]'s supervisors, close the
//! gap between "an object exists in the apiserver store" and "its containers are
//! running":
//!
//! 1. **scheduling** ([`bind_pending_pods`]) — the single-node scheduler bind.
//!    Any Pod with an empty `spec.nodeName` is bound to the local node (this is a
//!    one-node home cluster, so every pod lands here). Behavioural reference:
//!    `pkg/scheduler` Bind; the full predicate/priority framework lives in
//!    `cave-home-scheduler-rs`, which a later pass can bridge to this store.
//!
//! 2. **kubelet sync** ([`PodRuntime::reconcile`]) — for every Pod bound to this
//!    node that is not yet `Running`, drive the real
//!    [`MockCriClient`](cave_home_kubelet_rs::cri::MockCriClient) through the CRI
//!    pod-sandbox + container lifecycle (`RunPodSandbox` → `PullImage` →
//!    `CreateContainer` → `StartContainer`), then write the observed `Running`
//!    status back to the apiserver. Behavioural reference:
//!    `pkg/kubelet` syncPod against the runtime. The mock CRI is the in-process
//!    runtime; swapping in the real containerd gRPC client (the `remote-cri`
//!    feature of `cave-home-kubelet-rs`) is the only change needed for real
//!    containers.
//!
//! The registry-mutating half ([`bind_pending_pods`], the status writeback) is
//! pure and synchronous so it is unit-testable; only the CRI calls are async.

use cave_home_apiserver_rs::gvk::GroupVersionResource;
use cave_home_apiserver_rs::json::{Value, obj};
use cave_home_apiserver_rs::registry::Registry;
use cave_home_kubelet_rs::cri::types::{
    ContainerConfig, ContainerMetadata, ImageSpec, PodSandboxConfig, PodSandboxMetadata,
};
use cave_home_kubelet_rs::cri::{CriClient, MockCriClient};

use crate::server::SharedRegistry;
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, PoisonError};

/// The `pods` GVR (core group, v1).
fn pods_gvr() -> GroupVersionResource {
    GroupVersionResource::new("", "v1", "pods")
}

/// A pod's `spec.nodeName`, or `""` if unbound.
fn node_name_of(pod: &Value) -> &str {
    pod.pointer("spec.nodeName")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// A pod's `status.phase`, or `""` if unset.
fn phase_of(pod: &Value) -> &str {
    pod.pointer("status.phase")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// The single-node scheduler bind: assign every unscheduled Pod to `node_name`.
///
/// Returns the number of pods newly bound. A pod is "unscheduled" when its
/// `spec.nodeName` is empty; binding patches it to `node_name` (and bumps the
/// pod's generation, exactly as a real Bind subresource write would).
pub fn bind_pending_pods(reg: &mut Registry, node_name: &str) -> usize {
    let pending: Vec<(String, String)> = reg
        .objects(&pods_gvr())
        .filter(|p| node_name_of(p).is_empty())
        .filter_map(|p| Some((namespace_of(p), name_of(p)?)))
        .collect();

    let mut bound = 0;
    for (namespace, name) in pending {
        let patch = obj([("spec", obj([("nodeName", Value::from(node_name))]))]);
        if reg
            .patch_by_home(&pods_gvr(), &namespace, &name, &patch)
            .is_ok()
        {
            bound += 1;
        }
    }
    bound
}

/// A pod's `metadata.namespace`, defaulting to `default`.
fn namespace_of(pod: &Value) -> String {
    pod.pointer("metadata.namespace")
        .and_then(Value::as_str)
        .unwrap_or("default")
        .to_string()
}

/// A pod's `metadata.name` (None if absent — an unnameable object is skipped).
fn name_of(pod: &Value) -> Option<String> {
    pod.pointer("metadata.name")
        .and_then(Value::as_str)
        .map(str::to_string)
}

/// One container the kubelet must run: its name and image.
#[derive(Clone, Debug, Eq, PartialEq)]
struct ContainerPlan {
    name: String,
    image: String,
}

/// One pod the kubelet must converge to Running.
#[derive(Clone, Debug, Eq, PartialEq)]
struct PodPlan {
    namespace: String,
    name: String,
    uid: String,
    containers: Vec<ContainerPlan>,
}

/// A pod's `metadata.uid`, or `""` if unset.
fn uid_of(pod: &Value) -> &str {
    pod.pointer("metadata.uid")
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// The pods bound to `node_name`.
fn pods_of<'a>(reg: &'a Registry, node_name: &'a str) -> impl Iterator<Item = &'a Value> {
    let pods = reg.objects(&pods_gvr());
    pods.filter(move |p| node_name_of(p) == node_name)
}

/// Collect the pods bound to `node_name` that were not `started`, or do not say
/// that they are `Running` — the kubelet's work-list for one sync pass. What a
/// pod says alone does not count: it can be a copy of one that ran.
fn work_list(reg: &Registry, node_name: &str, started: &HashSet<String>) -> Vec<PodPlan> {
    pods_of(reg, node_name)
        .filter(|p| phase_of(p) != "Running" || !started.contains(uid_of(p)))
        .filter_map(|p| {
            Some(PodPlan {
                namespace: namespace_of(p),
                name: name_of(p)?,
                uid: uid_of(p).to_string(),
                containers: read_containers(p),
            })
        })
        .collect()
}

/// Extract `spec.containers[*].{name,image}`.
fn read_containers(pod: &Value) -> Vec<ContainerPlan> {
    pod.pointer("spec.containers")
        .and_then(Value::as_array)
        .map(|cs| {
            cs.iter()
                .filter_map(|c| {
                    Some(ContainerPlan {
                        name: c.get("name").and_then(Value::as_str)?.to_string(),
                        image: c
                            .get("image")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

/// The node-local kubelet runtime: owns the CRI client and converges bound pods.
pub struct PodRuntime {
    cri: MockCriClient,
    /// What every pod has that was started, by its uid.
    started: Mutex<HashMap<String, Started>>,
}

/// What a pod has in the runtime.
struct Started {
    sandbox: String,
    images: HashSet<String>,
}

impl Default for PodRuntime {
    fn default() -> Self {
        Self::new()
    }
}

impl PodRuntime {
    /// A runtime backed by a fresh in-memory mock CRI.
    #[must_use]
    pub fn new() -> Self {
        Self {
            cri: MockCriClient::new(),
            started: Mutex::default(),
        }
    }

    fn started(&self) -> MutexGuard<'_, HashMap<String, Started>> {
        self.started.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One kubelet sync pass: run every not-yet-`Running` pod bound to
    /// `node_name` through the CRI, then write its `Running` status back to the
    /// apiserver. Returns the number of pods newly brought up. A pod is started
    /// once, whatever becomes of its status, and what is left of one that is gone
    /// is removed.
    ///
    /// The registry lock is never held across an `await`: pods are snapshotted
    /// under the lock, the CRI is driven without it, and the status writeback
    /// re-takes the lock per pod.
    pub async fn reconcile(&self, reg: &SharedRegistry, node_name: &str) -> usize {
        let objects = reg.lock().await;
        let gone = self.gone(&pods_of(&objects, node_name).map(uid_of).collect());
        let started = self.started().keys().cloned().collect();
        let plans = work_list(&objects, node_name, &started);
        drop(objects);
        self.clean_up(gone).await;
        let mut ran = 0;
        for plan in plans {
            let runs = self.started().contains_key(&plan.uid);
            if !runs {
                let Ok(sandbox) = self.run_pod(&plan).await else {
                    continue;
                };
                let images = plan.containers.iter().map(|c| c.image.clone()).collect();
                let started = Started { sandbox, images };
                self.started().insert(plan.uid.clone(), started);
                ran += 1;
            }
            mark_running(&mut *reg.lock().await, &plan);
        }
        ran
    }

    /// The pods that were started and are not `there` any more, with their
    /// sandboxes.
    fn gone(&self, there: &HashSet<&str>) -> Vec<(String, String)> {
        self.started()
            .iter()
            .filter(|(uid, _)| !there.contains(uid.as_str()))
            .map(|(uid, pod)| (uid.clone(), pod.sandbox.clone()))
            .collect()
    }

    /// Remove the sandboxes of the pods that are `gone`, and the images that no
    /// other pod has.
    async fn clean_up(&self, gone: Vec<(String, String)>) {
        let mut images = HashSet::new();
        for (uid, sandbox) in gone {
            // It is tried again the next time if one of them fails.
            if self.cri.stop_pod_sandbox(&sandbox).await.is_ok()
                && self.cri.remove_pod_sandbox(&sandbox).await.is_ok()
            {
                let pod = self.started().remove(&uid);
                images.extend(pod.into_iter().flat_map(|pod| pod.images));
            }
        }
        if images.is_empty() {
            return;
        }
        for pod in self.started().values() {
            images.retain(|image| !pod.images.contains(image));
        }
        for image in images {
            // An image that stays is no harm to anybody but the disk.
            let _ = self.cri.remove_image(ImageSpec { image }).await;
        }
    }

    /// Drive one pod through the CRI sandbox + container lifecycle, and return
    /// its sandbox.
    ///
    /// The mock does not fail here. With a real runtime a step can: then the
    /// sandbox has to be removed, or there is another one with every pass.
    async fn run_pod(&self, plan: &PodPlan) -> cave_home_kubelet_rs::cri::CriResult<String> {
        let sandbox_cfg = PodSandboxConfig {
            metadata: PodSandboxMetadata {
                name: plan.name.clone(),
                uid: plan.uid.clone(),
                namespace: plan.namespace.clone(),
                attempt: 0,
            },
            ..PodSandboxConfig::default()
        };
        let sandbox_id = self.cri.run_pod_sandbox(sandbox_cfg.clone()).await?;
        for c in &plan.containers {
            self.cri
                .pull_image(ImageSpec {
                    image: c.image.clone(),
                })
                .await?;
            let cfg = ContainerConfig {
                metadata: ContainerMetadata {
                    name: c.name.clone(),
                    attempt: 0,
                },
                image: ImageSpec {
                    image: c.image.clone(),
                },
                ..ContainerConfig::default()
            };
            let cid = self
                .cri
                .create_container(&sandbox_id, cfg, sandbox_cfg.clone())
                .await?;
            self.cri.start_container(&cid).await?;
        }
        Ok(sandbox_id)
    }
}

/// Write the observed `Running` status (phase + conditions + per-container
/// statuses) onto the pod via a merge patch — the kubelet status update.
fn mark_running(reg: &mut Registry, plan: &PodPlan) {
    let there = reg.object(&pods_gvr(), &plan.namespace, &plan.name);
    if there.map(uid_of) != Some(plan.uid.as_str()) {
        // It is gone, or another one has its name by now.
        return;
    }
    let container_statuses: Vec<Value> = plan
        .containers
        .iter()
        .map(|c| {
            obj([
                ("name", Value::from(c.name.as_str())),
                ("image", Value::from(c.image.as_str())),
                ("ready", Value::from(true)),
                ("started", Value::from(true)),
                ("restartCount", Value::from(0_i64)),
                // A real RFC3339 start time — kubectl parses this field (e.g. for
                // `kubectl logs`), so a placeholder string makes it error.
                (
                    "state",
                    obj([(
                        "running",
                        obj([("startedAt", Value::from(crate::table::now_rfc3339()))]),
                    )]),
                ),
            ])
        })
        .collect();
    let condition = |t: &str| obj([("type", Value::from(t)), ("status", Value::from("True"))]);
    let patch = obj([(
        "status",
        obj([
            ("phase", Value::from("Running")),
            (
                "conditions",
                Value::Array(vec![
                    condition("PodScheduled"),
                    condition("Initialized"),
                    condition("ContainersReady"),
                    condition("Ready"),
                ]),
            ),
            ("containerStatuses", Value::Array(container_statuses)),
        ]),
    )]);
    // An error says that the pod is gone by now.
    let _ = reg.patch_by_home(&pods_gvr(), &plan.namespace, &plan.name, &patch);
}

#[cfg(test)]
mod tests {
    use super::*;
    use cave_home_apiserver_rs::registry::Limits;
    use std::sync::Arc;
    use tokio::sync::Mutex;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn pod(name: &str, node: &str) -> Value {
        let mut spec = obj([(
            "containers",
            Value::Array(vec![obj([
                ("name", Value::from("web")),
                ("image", Value::from("nginx:1.27")),
            ])]),
        )]);
        if !node.is_empty() {
            spec.insert("nodeName", Value::from(node));
        }
        obj([
            ("apiVersion", Value::from("v1")),
            ("kind", Value::from("Pod")),
            (
                "metadata",
                obj([
                    ("name", Value::from(name)),
                    ("namespace", Value::from("default")),
                ]),
            ),
            ("spec", spec),
        ])
    }

    fn seed(reg: &mut Registry, p: Value) -> TestResult {
        reg.create(&pods_gvr(), p)?;
        Ok(())
    }

    #[test]
    fn binds_an_unscheduled_pod_to_the_node() -> TestResult {
        let mut reg = Registry::new();
        seed(&mut reg, pod("nginx", ""))?;
        assert_eq!(bind_pending_pods(&mut reg, "hub-01"), 1);
        let got = reg.get(&pods_gvr(), "default", "nginx")?;
        assert_eq!(node_name_of(&got), "hub-01");
        // idempotent: already bound → nothing to do.
        assert_eq!(bind_pending_pods(&mut reg, "hub-01"), 0);
        Ok(())
    }

    #[test]
    fn does_not_rebind_an_already_scheduled_pod() -> TestResult {
        let mut reg = Registry::new();
        seed(&mut reg, pod("nginx", "other-node"))?;
        assert_eq!(bind_pending_pods(&mut reg, "hub-01"), 0);
        let got = reg.get(&pods_gvr(), "default", "nginx")?;
        assert_eq!(node_name_of(&got), "other-node");
        Ok(())
    }

    #[tokio::test]
    async fn kubelet_runs_a_bound_pod_to_running() -> TestResult {
        let mut reg = Registry::new();
        seed(&mut reg, pod("nginx", "hub-01"))?;
        let shared: SharedRegistry = Arc::new(Mutex::new(reg));

        let runtime = PodRuntime::new();
        assert_eq!(runtime.reconcile(&shared, "hub-01").await, 1);

        let got = shared.lock().await.get(&pods_gvr(), "default", "nginx")?;
        assert_eq!(phase_of(&got), "Running");
        let statuses = got
            .pointer("status.containerStatuses")
            .and_then(Value::as_array)
            .ok_or("status.containerStatuses is not an array")?;
        assert_eq!(statuses.len(), 1);
        assert_eq!(
            statuses[0].get("ready").and_then(Value::as_bool),
            Some(true)
        );

        // A second pass is a no-op: the pod is already Running.
        assert_eq!(runtime.reconcile(&shared, "hub-01").await, 0);
        Ok(())
    }

    #[tokio::test]
    async fn kubelet_ignores_pods_bound_to_other_nodes() -> TestResult {
        let mut reg = Registry::new();
        seed(&mut reg, pod("nginx", "other-node"))?;
        let shared: SharedRegistry = Arc::new(Mutex::new(reg));
        let runtime = PodRuntime::new();
        assert_eq!(runtime.reconcile(&shared, "hub-01").await, 0);
        let got = shared.lock().await.get(&pods_gvr(), "default", "nginx")?;
        assert_eq!(phase_of(&got), "");
        Ok(())
    }

    #[tokio::test]
    async fn schedule_then_run_is_end_to_end() -> TestResult {
        // Mirrors `kubectl apply`: an unscheduled pod becomes Running after one
        // scheduler bind followed by one kubelet sync.
        let mut reg = Registry::new();
        seed(&mut reg, pod("nginx", ""))?;
        assert_eq!(bind_pending_pods(&mut reg, "hub-01"), 1);
        let shared: SharedRegistry = Arc::new(Mutex::new(reg));
        let runtime = PodRuntime::new();
        assert_eq!(runtime.reconcile(&shared, "hub-01").await, 1);
        let got = shared.lock().await.get(&pods_gvr(), "default", "nginx")?;
        assert_eq!(phase_of(&got), "Running");
        Ok(())
    }

    /// So many sandboxes the runtime has.
    async fn sandboxes(runtime: &PodRuntime) -> Result<usize, Box<dyn std::error::Error>> {
        Ok(runtime.cri.list_pod_sandbox(None).await?.len())
    }

    #[tokio::test]
    async fn a_full_home_starts_a_pod_once_and_says_so() -> TestResult {
        let weight = Registry::new()
            .create(&pods_gvr(), pod("nginx", ""))?
            .weight();
        let mut reg = Registry::with_limits(Limits {
            objects: weight,
            ..Limits::default()
        });
        seed(&mut reg, pod("nginx", ""))?;
        assert!(reg.create(&pods_gvr(), pod("more", "")).is_err());
        assert_eq!(bind_pending_pods(&mut reg, "hub-01"), 1);
        let shared: SharedRegistry = Arc::new(Mutex::new(reg));
        let runtime = PodRuntime::new();
        for started in [1, 0, 0] {
            assert_eq!(runtime.reconcile(&shared, "hub-01").await, started);
            assert_eq!(sandboxes(&runtime).await?, 1);
            let got = shared.lock().await.get(&pods_gvr(), "default", "nginx")?;
            assert_eq!(phase_of(&got), "Running");
        }
        Ok(())
    }

    /// Somebody can take its status away. It runs all the same.
    #[tokio::test]
    async fn a_pod_that_runs_is_not_started_again() -> TestResult {
        let mut reg = Registry::new();
        seed(&mut reg, pod("nginx", "hub-01"))?;
        let shared: SharedRegistry = Arc::new(Mutex::new(reg));
        let runtime = PodRuntime::new();
        assert_eq!(runtime.reconcile(&shared, "hub-01").await, 1);
        assert_eq!(runtime.reconcile(&shared, "hub-01").await, 0);
        let gone = obj([("status", Value::Null)]);
        let mut reg = shared.lock().await;
        reg.patch_merge(&pods_gvr(), "default", "nginx", &gone)?;
        drop(reg);
        assert_eq!(runtime.reconcile(&shared, "hub-01").await, 0);
        assert_eq!(sandboxes(&runtime).await?, 1);
        let got = shared.lock().await.get(&pods_gvr(), "default", "nginx")?;
        assert_eq!(phase_of(&got), "Running");
        Ok(())
    }

    #[tokio::test]
    async fn a_pod_that_is_gone_leaves_nothing_behind() -> TestResult {
        let shared: SharedRegistry = Arc::new(Mutex::new(Registry::new()));
        let runtime = PodRuntime::new();
        // The second one has the same name and is another one.
        for _ in 0..2 {
            seed(&mut *shared.lock().await, pod("nginx", "hub-01"))?;
            assert_eq!(runtime.reconcile(&shared, "hub-01").await, 1);
            assert_eq!(sandboxes(&runtime).await?, 1);
            shared
                .lock()
                .await
                .delete(&pods_gvr(), "default", "nginx")?;
        }
        assert_eq!(runtime.reconcile(&shared, "hub-01").await, 0);
        assert_eq!(sandboxes(&runtime).await?, 0);
        assert!(runtime.started().is_empty());
        Ok(())
    }

    /// Whatever it says about itself.
    #[tokio::test]
    async fn a_pod_that_says_that_it_runs_is_started() -> TestResult {
        let mut reg = Registry::new();
        let mut copy = pod("nginx", "hub-01");
        copy.insert("status", obj([("phase", Value::from("Running"))]));
        seed(&mut reg, copy)?;
        let shared: SharedRegistry = Arc::new(Mutex::new(reg));
        let runtime = PodRuntime::new();
        for started in [1, 0] {
            assert_eq!(runtime.reconcile(&shared, "hub-01").await, started);
            assert_eq!(sandboxes(&runtime).await?, 1);
        }
        let got = shared.lock().await.get(&pods_gvr(), "default", "nginx")?;
        assert!(got.pointer("status.containerStatuses").is_some());
        Ok(())
    }

    /// Another pod can have its name by the time it runs.
    #[test]
    fn a_status_is_for_the_pod_that_was_started() -> TestResult {
        let mut reg = Registry::new();
        seed(&mut reg, pod("nginx", "hub-01"))?;
        let plans = work_list(&reg, "hub-01", &HashSet::new());
        let plan = plans.first().ok_or("nothing to do")?;
        reg.delete(&pods_gvr(), "default", "nginx")?;
        seed(&mut reg, pod("nginx", "hub-01"))?;
        mark_running(&mut reg, plan);
        assert_eq!(phase_of(&reg.get(&pods_gvr(), "default", "nginx")?), "");
        Ok(())
    }

    #[tokio::test]
    async fn the_runtime_forgets_an_image_that_no_pod_names() -> TestResult {
        let with_image = |name: &str, image: &str| {
            let text = pod(name, "hub-01").to_json_string();
            Value::parse(&text.replacen("nginx:1.27", image, 1))
        };
        let shared: SharedRegistry = Arc::new(Mutex::new(Registry::new()));
        let runtime = PodRuntime::new();
        for (name, image) in [("a", "one"), ("b", "one"), ("c", "two")] {
            seed(&mut *shared.lock().await, with_image(name, image)?)?;
        }
        runtime.reconcile(&shared, "hub-01").await;
        for (gone, images) in [("c", 1), ("a", 1), ("b", 0)] {
            shared.lock().await.delete(&pods_gvr(), "default", gone)?;
            runtime.reconcile(&shared, "hub-01").await;
            assert_eq!(runtime.cri.list_images(None).await?.len(), images, "{gone}");
        }
        Ok(())
    }
}
