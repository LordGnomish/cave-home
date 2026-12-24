// SPDX-License-Identifier: Apache-2.0
//! What a request can change and what it cannot, as a kube-apiserver 1.38.0 has
//! it. Each of these would otherwise do something nobody has meant.

use cave_home_apiserver_rs::gvk::GroupVersionResource;
use cave_home_apiserver_rs::json::Value;
use cave_home_apiserver_rs::selector::{is_label_value, is_qualified_name};
use cave_home_apiserver_rs::status::{Status, StatusReason};

/// Whether the labels, the annotations and the finalizers of `object` are some.
/// If one of them has another form than it can have, that is `wrong_form`:
/// `BadRequest` for an object, `Invalid` for a patch.
///
/// # Errors
/// `Invalid`, or `wrong_form`.
pub fn check_metadata(object: &Value, wrong_form: StatusReason) -> Result<(), Status> {
    let part = |key: &str| {
        let part = object.get("metadata").and_then(|it| it.get(key));
        part.filter(|part| !part.is_null())
    };
    let wrong = |key: &str| Status::new(wrong_form, format!("`{key}` has texts, and nothing else"));
    for key in ["labels", "annotations"] {
        let Some(entries) = part(key) else { continue };
        for (name, value) in entries.as_object().ok_or_else(|| wrong(key))? {
            let value = value.as_str().ok_or_else(|| wrong(key))?;
            // The capital letters of an annotation do not matter.
            let is_name = if key == "labels" {
                is_qualified_name(name)
            } else {
                is_qualified_name(&name.to_lowercase())
            };
            if !is_name || (key == "labels" && !is_label_value(value)) {
                let why = format!("{name:?} with {value:?} cannot be among the `{key}`");
                return Err(Status::invalid(why));
            }
        }
    }
    if let Some(finalizers) = part("finalizers") {
        for name in finalizers.as_array().ok_or_else(|| wrong("finalizers"))? {
            let name = name.as_str().ok_or_else(|| wrong("finalizers"))?;
            let is_known = ["orphan", "foregroundDeletion", "kubernetes"].contains(&name);
            let has_domain = name.contains('/') && is_qualified_name(name);
            if !is_known && !has_domain {
                let why = format!("{name:?} is no finalizer: it needs a domain before a `/`");
                return Err(Status::invalid(why));
            }
        }
    }
    Ok(())
}

/// Whether the object `old` can become `new`.
///
/// # Errors
/// `Invalid` with what stays as it is.
pub fn check_change(gvr: &GroupVersionResource, old: &Value, new: &Value) -> Result<(), Status> {
    let is_same = |path: &str| old.pointer(path) == new.pointer(path);
    let refuse = |why: &str| Err(Status::invalid(why));
    if old.pointer("metadata.deletionTimestamp").is_some() {
        let list = |object: &Value| {
            let list = object.pointer("metadata.finalizers");
            list.and_then(Value::as_array).unwrap_or_default().to_vec()
        };
        let there = list(old);
        if list(new).iter().any(|name| !there.contains(name)) {
            return refuse("this object is going, and gets no new finalizer");
        }
    }
    match &*gvr.resource {
        "configmaps" | "secrets" if old.get("immutable") == Some(&Value::Bool(true)) => {
            let contents = ["immutable", "data", "binaryData", "stringData", "type"];
            if !contents.into_iter().all(is_same) {
                return refuse("this object says that it is `immutable`: make a new one instead");
            }
        }
        "pods" => {
            let node = old.pointer("spec.nodeName").and_then(Value::as_str);
            if node.is_some_and(|node| !node.is_empty()) && !is_same("spec.nodeName") {
                return refuse("a pod stays on its node");
            }
        }
        _ => {}
    }
    Ok(())
}

/// Whether the object `name` can be deleted at all.
///
/// # Errors
/// `Forbidden` for the namespaces that a home always has.
pub fn check_deletion(gvr: &GroupVersionResource, name: &str) -> Result<(), Status> {
    let always_there = ["default", "kube-system", "kube-public"];
    if gvr.resource == "namespaces" && always_there.contains(&name) {
        let why = format!("the namespace {name:?} cannot be deleted");
        return Err(Status::forbidden(why));
    }
    Ok(())
}

/// Whether `options`, the `DeleteOptions` of a request, are some, and are about
/// the object that is `there`.
///
/// # Errors
/// `BadRequest` or `Invalid` if they are none, `Conflict` if they are about
/// another object.
pub fn check_options(there: Option<&Value>, options: &Value) -> Result<(), Status> {
    let bad = |key: &str| Err(Status::bad_request(format!("`{key}` cannot be read here")));
    let given = |key: &str| options.get(key).filter(|it| !it.is_null());
    if given("kind").is_some_and(|kind| kind.as_str() != Some("DeleteOptions")) {
        return bad("kind");
    }
    if let Some(tries) = given("dryRun") {
        if tries.as_array().is_none_or(|tries| !tries.is_empty()) {
            return Err(Status::bad_request(super::NO_TRIAL));
        }
    }
    if given("gracePeriodSeconds").is_some_and(|it| !matches!(it, Value::Number(_))) {
        return bad("gracePeriodSeconds");
    }
    let orphans = given("orphanDependents");
    if orphans.is_some_and(|it| it.as_bool().is_none()) {
        return bad("orphanDependents");
    }
    if let Some(policy) = given("propagationPolicy") {
        match policy.as_str() {
            None => return bad("propagationPolicy"),
            Some("Orphan" | "Background" | "Foreground") if orphans.is_none() => {}
            Some(_) => {
                let why = "`propagationPolicy` is `Orphan`, `Background` or `Foreground`, and \
                           `orphanDependents` is not there then";
                return Err(Status::invalid(why));
            }
        }
    }
    let Some(preconditions) = given("preconditions") else {
        return Ok(());
    };
    if preconditions.as_object().is_none() {
        return bad("preconditions");
    }
    for key in ["uid", "resourceVersion"] {
        let expected = preconditions.get(key).filter(|it| !it.is_null());
        if expected.is_some_and(|it| it.as_str().is_none()) {
            return bad(key);
        }
        let is = there.and_then(|there| there.pointer(&format!("metadata.{key}")));
        if there.is_some() && expected.is_some() && expected != is {
            let why = format!("this object has another `{key}` now, and nothing was done");
            return Err(Status::conflict(why));
        }
    }
    Ok(())
}
