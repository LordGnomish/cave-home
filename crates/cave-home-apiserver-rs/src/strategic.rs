// SPDX-License-Identifier: Apache-2.0
//! Strategic merge patch: a merge patch that knows which lists of Kubernetes
//! are sets of things with a name.
//!
//! `kubectl apply`, `edit` and `set` send it. It has one container in it, for
//! example, and means that one: the others stay. RFC 7396 would replace the
//! list.
//!
//! Behavioural reference: Kubernetes, "Strategic Merge Patch" (sig-api-machinery)
//! and "Update API Objects in Place Using kubectl patch"; which lists are merged
//! by which key is what the `OpenAPI` document of release 1.38.0 says
//! (`x-kubernetes-patch-merge-key`). The answers of a kube-apiserver of that
//! release are the expectations of the tests.

use crate::json::Value;
use crate::status::Status;
use std::collections::{BTreeMap, BTreeSet};

type Object = BTreeMap<String, Value>;

/// The directives in a patch.
const PATCH: &str = "$patch";
const RETAIN: &str = "$retainKeys";
const ORDER: &str = "$setElementOrder/";
const DELETE_FROM: &str = "$deleteFromPrimitiveList/";

/// What an object is, as far as it has a list that is merged somewhere in it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Is {
    /// Nothing in it is merged but objects.
    Plain,
    Metadata,
    Pod,
    PodSpec,
    PodStatus,
    Container,
    /// Something that makes pods: its `spec` has a `template`.
    Maker,
    MakerSpec,
    /// A `CronJob`, which makes something that makes pods.
    CronJob,
    CronJobSpec,
    Scheduling,
    Service,
    ServiceSpec,
    ServiceAccount,
    /// Only its `status` has `conditions`.
    Conditional,
    Conditions,
    Node,
    NodeSpec,
    NodeStatus,
}

/// How a list is merged.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Merge {
    /// It is replaced.
    No,
    /// Its objects are the same when they have the same value for this key.
    By(&'static str),
    /// It is a set of texts.
    Values,
}

impl Is {
    fn a(resource: &str) -> Self {
        match resource {
            "pods" => Self::Pod,
            "deployments" | "replicasets" | "statefulsets" | "daemonsets" | "jobs" => Self::Maker,
            "cronjobs" => Self::CronJob,
            "services" => Self::Service,
            "serviceaccounts" => Self::ServiceAccount,
            "namespaces" => Self::Conditional,
            "nodes" => Self::Node,
            _ => Self::Plain,
        }
    }

    /// What is in the field `name` of it, and how that is merged if it is a list.
    fn field(self, name: &str) -> (Self, Merge) {
        use Merge::{By, No, Values};
        match (self, name) {
            (Self::Metadata, "finalizers") | (Self::NodeSpec, "podCIDRs") => (Self::Plain, Values),
            (Self::Metadata, "ownerReferences") => (Self::Plain, By("uid")),
            (Self::Conditions | Self::PodStatus | Self::NodeStatus, "conditions")
            | (Self::NodeStatus, "addresses") => (Self::Plain, By("type")),

            (Self::PodSpec, "containers" | "initContainers" | "ephemeralContainers") => {
                (Self::Container, By("name"))
            }
            (
                Self::PodSpec,
                "volumes" | "imagePullSecrets" | "resourceClaims" | "schedulingGates"
                | "evictionResponders",
            )
            | (Self::PodStatus, "resourceClaimStatuses" | "volumeStatuses")
            | (Self::Scheduling, "resourceClaims")
            | (Self::ServiceAccount, "secrets")
            | (Self::Container, "env") => (Self::Plain, By("name")),
            (Self::PodSpec, "hostAliases") | (Self::PodStatus, "hostIPs" | "podIPs") => {
                (Self::Plain, By("ip"))
            }
            (Self::PodSpec, "topologySpreadConstraints") => (Self::Plain, By("topologyKey")),
            (Self::Container, "ports") => (Self::Plain, By("containerPort")),
            (Self::Container, "volumeMounts") => (Self::Plain, By("mountPath")),
            (Self::Container, "volumeDevices") => (Self::Plain, By("devicePath")),
            (Self::ServiceSpec, "ports") => (Self::Plain, By("port")),

            (Self::Pod, "spec") => (Self::PodSpec, No),
            (Self::Pod, "status") => (Self::PodStatus, No),
            (Self::Maker, "spec") => (Self::MakerSpec, No),
            (Self::MakerSpec, "template") => (Self::Pod, No),
            (Self::MakerSpec, "scheduling") => (Self::Scheduling, No),
            (Self::CronJob, "spec") => (Self::CronJobSpec, No),
            (Self::CronJobSpec, "jobTemplate") => (Self::Maker, No),
            (Self::Service, "spec") => (Self::ServiceSpec, No),
            (Self::Node, "spec") => (Self::NodeSpec, No),
            (Self::Node, "status") => (Self::NodeStatus, No),
            (Self::Maker | Self::Service | Self::Conditional, "status") => (Self::Conditions, No),
            (Self::Plain, _) => (Self::Plain, No),
            (_, "metadata") => (Self::Metadata, No),
            _ => (Self::Plain, No),
        }
    }
}

/// Apply a strategic merge patch to `target`, an object of the kind that paths
/// call `resource`.
///
/// # Errors
/// `BadRequest` if the patch has a directive that is none, or an element of a
/// merged list does not say which one it is.
pub fn apply_strategic_patch(
    resource: &str,
    target: &Value,
    patch: &Value,
) -> Result<Value, Status> {
    let patch = patch
        .as_object()
        .ok_or_else(|| Status::bad_request("a strategic merge patch is an object"))?;
    let nothing = Object::new();
    let target = target.as_object().unwrap_or(&nothing);
    let is = match Is::a(resource) {
        // Everything has metadata.
        Is::Plain => Is::Conditional,
        is => is,
    };
    Ok(Value::Object(merged_object(target, patch, is)?))
}

fn merged_object(target: &Object, patch: &Object, is: Is) -> Result<Object, Status> {
    match patch.get(PATCH).map(|it| it.as_str().unwrap_or_default()) {
        None | Some("merge") => {}
        Some("delete") => return Ok(Object::new()),
        Some("replace") => {
            let mut replaced = patch.clone();
            replaced.remove(PATCH);
            return Ok(replaced);
        }
        Some(other) => return Err(unknown(&format!("{PATCH}: {other}"))),
    }
    let mut merged = target.clone();
    if let Some(retained) = patch.get(RETAIN) {
        let retained = list_of(RETAIN, retained)?;
        let retained: BTreeSet<_> = retained.iter().filter_map(Value::as_str).collect();
        let is_new = |(key, value): (&String, &Value)| !key.starts_with('$') && !value.is_null();
        if patch
            .iter()
            .any(|it| is_new(it) && !retained.contains(it.0.as_str()))
        {
            let why = format!("a key of this patch is not among its `{RETAIN}`");
            return Err(Status::bad_request(why));
        }
        merged.retain(|key, _| retained.contains(key.as_str()));
    }
    for (key, value) in patch {
        if let Some(name) = key.strip_prefix(DELETE_FROM) {
            let gone = places(list_of(key, value)?, Merge::Values);
            if let Some(Value::Array(there)) = merged.get_mut(name) {
                there.retain(|it| !gone.contains_key(&known_by(it, Merge::Values)));
            }
        }
    }
    for (key, value) in patch {
        if key.starts_with('$') {
            let is_known = key == PATCH
                || key == RETAIN
                || key.starts_with(ORDER)
                || key.starts_with(DELETE_FROM);
            if is_known {
                continue;
            }
            return Err(unknown(key));
        }
        let (field, merge) = is.field(key);
        let is_gone = value.is_null() || value.get(PATCH).and_then(Value::as_str) == Some("delete");
        if is_gone {
            merged.remove(key);
            continue;
        }
        let value = match (merged.get(key), value) {
            (there, Value::Object(patch)) => {
                let nothing = Object::new();
                let there = there.and_then(Value::as_object).unwrap_or(&nothing);
                Value::Object(merged_object(there, patch, field)?)
            }
            (there, Value::Array(patch)) => {
                let there = there.and_then(Value::as_array).unwrap_or_default();
                Value::Array(merged_list(there, patch, field, merge)?)
            }
            (_, value) => value.clone(),
        };
        merged.insert(key.clone(), value);
    }
    for (key, order) in patch {
        let Some(name) = key.strip_prefix(ORDER) else {
            continue;
        };
        let order = list_of(key, order)?;
        let before = target.get(name).and_then(Value::as_array);
        if let Some(Value::Array(there)) = merged.get_mut(name) {
            let by = is.field(name).1;
            *there = in_order(std::mem::take(there), order, before.unwrap_or_default(), by);
        }
    }
    Ok(merged)
}

fn merged_list(
    target: &[Value],
    patch: &[Value],
    is: Is,
    merge: Merge,
) -> Result<Vec<Value>, Status> {
    let by = match merge {
        Merge::No => return Ok(patch.to_vec()),
        Merge::Values => {
            let mut known = BTreeSet::new();
            let both = target.iter().chain(patch);
            let merged = both.filter(|it| known.insert(known_by(it, merge)));
            return Ok(in_order(merged.cloned().collect(), patch, target, merge));
        }
        Merge::By(by) => by,
    };
    let directive = |item: &Value| item.get(PATCH).and_then(Value::as_str).map(str::to_owned);
    if patch
        .iter()
        .any(|item| directive(item).as_deref() == Some("replace"))
    {
        let rest = patch.iter().filter(|item| directive(item).is_none());
        return Ok(rest.cloned().collect());
    }
    // First goes what is to go, and then the rest comes, as in Kubernetes.
    let mut goes = BTreeSet::new();
    let mut comes = Vec::new();
    for item in patch {
        let is_named = item.get(by).is_some_and(|which| !which.is_null());
        let (true, Some(patch)) = (is_named, item.as_object()) else {
            let why = format!("something in a list of this patch does not say its `{by}`");
            return Err(Status::bad_request(why));
        };
        match directive(item).as_deref() {
            None => comes.push((known_by(item, merge), patch)),
            Some("delete") => {
                goes.insert(known_by(item, merge));
            }
            Some(other) => return Err(unknown(&format!("{PATCH}: {other}"))),
        }
    }
    let stays = |it: &&Value| !goes.contains(&known_by(it, merge));
    let mut merged: Vec<_> = target.iter().filter(stays).cloned().collect();
    let mut places = places(&merged, merge);
    let nothing = Object::new();
    for (name, patch) in comes {
        if let Some(there) = places.get(&name).and_then(|it| merged.get_mut(*it)) {
            let changed = merged_object(there.as_object().unwrap_or(&nothing), patch, is)?;
            *there = Value::Object(changed);
        } else {
            places.insert(name, merged.len());
            merged.push(Value::Object(merged_object(&nothing, patch, is)?));
        }
    }
    // Without another word the order is that of the patch.
    Ok(in_order(merged, patch, target, merge))
}

/// `merged` in the order that the patch has said. What the patch does not name
/// stays before what came after it `before`.
fn in_order(merged: Vec<Value>, order: &[Value], before: &[Value], merge: Merge) -> Vec<Value> {
    let (order, before) = (places(order, merge), places(before, merge));
    let place = |places: &Places, item: &Value| places.get(&known_by(item, merge)).copied();
    let (mut named, others): (Vec<_>, Vec<_>) = merged
        .into_iter()
        .partition(|item| place(&order, item).is_some());
    named.sort_by_cached_key(|item| place(&order, item));
    let mut others = others.into_iter().peekable();
    let mut sorted = Vec::new();
    for item in named {
        let own = place(&before, &item);
        // All the others were there before. One that is new comes before them.
        let comes_first = |other: &Value| place(&before, other) < own;
        while let Some(other) = others.next_if(comes_first) {
            sorted.push(other);
        }
        sorted.push(item);
    }
    sorted.extend(others);
    sorted
}

/// The first place of everything in a list, by what it is [`known_by`]. So a list
/// with many thousands is looked through once, and not once for each of them.
type Places = BTreeMap<String, usize>;

fn places(list: &[Value], merge: Merge) -> Places {
    let mut places = Places::new();
    for (place, item) in list.iter().enumerate() {
        places.entry(known_by(item, merge)).or_insert(place);
    }
    places
}

/// What `item` is the same by as another one in its list.
fn known_by(item: &Value, merge: Merge) -> String {
    match merge {
        Merge::By(by) => item.get(by).unwrap_or(&Value::Null).to_json_string(),
        _ => item.to_json_string(),
    }
}

fn list_of<'a>(key: &str, value: &'a Value) -> Result<&'a [Value], Status> {
    let why = || Status::bad_request(format!("`{key}` in a patch is a list"));
    value.as_array().ok_or_else(why)
}

fn unknown(directive: &str) -> Status {
    Status::bad_request(format!("your home does not know `{directive}` in a patch"))
}

#[cfg(test)]
mod tests {
    use super::apply_strategic_patch;
    use crate::json::Value;
    use std::time::{Duration, Instant};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// A resource, what is there, a patch, and what is there then. Each of them
    /// is what a kube-apiserver 1.38.0 makes of it, without the defaults it adds.
    const CASES: [(&str, &str, &str, &str); 25] = include!("strategic/cases.in");

    #[test]
    fn a_patch_does_what_it_does_in_kubernetes() -> TestResult {
        for (resource, there, patch, expected) in CASES {
            let there = Value::parse(there)?;
            let patched = apply_strategic_patch(resource, &there, &Value::parse(patch)?)?;
            assert_eq!(patched, Value::parse(expected)?, "{resource} {patch}");
        }
        Ok(())
    }

    #[test]
    fn a_patch_that_cannot_be_understood_is_refused() -> TestResult {
        let there = Value::parse(r#"{"spec":{"containers":[{"name":"a"}]}}"#)?;
        for patch in [
            r#"{"$patch":"nope"}"#,
            r#"{"$foo":"x"}"#,
            r#"{"spec":{"containers":[{"image":"x"}]}}"#,
            r#"{"spec":{"containers":["a"]}}"#,
            r#"{"spec":{"containers":[{"name":"a","$patch":"merge"}]}}"#,
            r#"{"spec":{"$retainKeys":["x"],"y":1}}"#,
            r#"{"spec":{"$retainKeys":"x"}}"#,
            r#"{"spec":{"$setElementOrder/containers":"a"}}"#,
            "[]",
        ] {
            let patched = apply_strategic_patch("pods", &there, &Value::parse(patch)?);
            assert_eq!(patched.map_err(|s| s.code), Err(400), "{patch}");
        }
        Ok(())
    }

    #[test]
    fn what_goes_and_comes_in_one_patch_is_new() -> TestResult {
        let there = Value::parse(r#"{"spec":{"containers":[{"name":"a","image":"x"}]}}"#)?;
        for list in [
            r#"[{"name":"a","tty":true},{"name":"a","$patch":"delete"}]"#,
            r#"[{"name":"a","$patch":"delete"},{"name":"a","tty":true}]"#,
        ] {
            let patch = Value::parse(&format!(r#"{{"spec":{{"containers":{list}}}}}"#))?;
            let patched = apply_strategic_patch("pods", &there, &patch)?;
            let expected = r#"{"spec":{"containers":[{"name":"a","tty":true}]}}"#;
            assert_eq!(patched, Value::parse(expected)?, "{list}");
        }
        Ok(())
    }

    /// All objects of the home wait for a patch. If each of these were looked for
    /// in the whole list, that would be minutes.
    #[test]
    fn a_long_list_is_merged_at_once() -> TestResult {
        let pod = |value: &str, first: u32| {
            let one = |n| format!(r#"{{"name":"E{n}","value":"{value}"}}"#);
            let env: Vec<_> = (first..first + 20_000).map(one).collect();
            let env = env.join(",");
            Value::parse(&format!(
                r#"{{"spec":{{"containers":[{{"name":"a","env":[{env}]}}]}}}}"#
            ))
        };
        let (there, patch) = (pod("old", 0)?, pod("new", 10_000)?);
        let begun = Instant::now();
        let patched = apply_strategic_patch("pods", &there, &patch)?;
        assert!(begun.elapsed() < Duration::from_secs(20), "{begun:?}");
        let containers = patched.pointer("spec.containers").and_then(Value::as_array);
        let env = containers.and_then(|it| it.first()?.get("env")?.as_array());
        let env = env.ok_or("no list")?;
        assert_eq!(env.len(), 30_000);
        let is_new = |it: &&Value| it.get("value").and_then(Value::as_str) == Some("new");
        assert_eq!(env.iter().filter(is_new).count(), 20_000);
        Ok(())
    }
}
