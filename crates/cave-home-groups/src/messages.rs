// SPDX-License-Identifier: Apache-2.0
//! `notify:` with the platform `group`: an action that writes to several people
//! (`components/group/notify.py`).

use cave_home_automation::service::service_handler;
use cave_home_configuration::{Expected, Findings, Node, Value as Given};
use cave_home_core::util::slugify;
use cave_home_hub::{Context, HassError, Home, ServiceRegistry, SupportsResponse};
use futures::future::join_all;
use serde_json::{Map, Value, json};
use std::sync::Arc;

const NOTIFY: &str = "notify";

/// What a message has.
const FIELDS: [&str; 4] = ["message", "title", "data", "target"];

/// An action that calls others.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Messages {
    /// Behind `notify.`
    pub name: String,
    /// Each with what is added to the message for it.
    to: Vec<(String, Map<String, Value>)>,
}

impl Messages {
    /// Reads `item` of the section `notify`.
    pub fn read(item: &Node, found: &Findings) -> Option<Self> {
        let block = item.block("a group for messages", found)?;
        let _ = block.field("platform");
        let name = block.needed("name", |node| {
            let name = slugify(node.to_text()?);
            let expected = Expected::Said("a name with a letter or a digit in it");
            (!name.is_empty()).then_some(name).ok_or(expected)
        });
        let services = block.needed("services", |node| Ok(node.clone()));
        block.finish();
        let mut to = Vec::new();
        for node in services.iter().flat_map(Node::items) {
            let Some(block) = node.block("one of the actions", found) else {
                continue;
            };
            let field = if block.field("service").is_some() {
                "service"
            } else {
                "action"
            };
            let action = block.needed(field, |node| {
                let action = node.to_text()?.trim();
                let action = action.strip_prefix("notify.").unwrap_or(action);
                let expected = Expected::Said("the name of an action such as `ada`");
                let is_right = !action.is_empty() && slugify(action) == action;
                is_right.then(|| action.to_owned()).ok_or(expected)
            });
            let more = block.take("data", |node| match value(node) {
                Value::Object(more) => Ok(more),
                _ => Err(Expected::Said("names with values")),
            });
            block.finish();
            to.extend(action.map(|action| (action, more.unwrap_or_default())));
        }
        Some(Self { name: name?, to })
    }

    /// The action, `notify.family` say.
    pub fn id(&self) -> String {
        format!("{NOTIFY}.{}", self.name)
    }

    /// The actions it calls.
    pub fn members(&self) -> Vec<String> {
        let actions = self.to.iter().map(|(action, _)| action);
        actions.map(|action| format!("{NOTIFY}.{action}")).collect()
    }

    /// What `data` is for the one that adds `more` to it. What the message says
    /// itself goes before that.
    fn with(data: &Map<String, Value>, more: &Map<String, Value>) -> Map<String, Value> {
        let mut all = data.clone();
        for (name, value) in more {
            match (all.get_mut(name), value) {
                (Some(Value::Object(there)), Value::Object(more)) => {
                    *there = Self::with(there, more);
                }
                (Some(_), _) => {}
                (None, value) => {
                    all.insert(name.clone(), value.clone());
                }
            }
        }
        all
    }

    /// Write to everybody. One who cannot be reached keeps nobody else from the
    /// message, and is a line in the log.
    async fn send(&self, services: &ServiceRegistry, data: &Map<String, Value>, why: &Context) {
        let there = data.iter().filter(|(_, value)| !is_nothing(value));
        let there: Map<String, Value> = there
            .map(|(name, value)| (name.clone(), value.clone()))
            .collect();
        let calls = self.to.iter().map(|(action, more)| {
            let data = Value::Object(Self::with(&there, more));
            let call = services.call(NOTIFY, action, Some(data), Some(why.clone()), false);
            async move { (action, call.await) }
        });
        for (action, sent) in join_all(calls).await {
            if let Err(error) = sent {
                tracing::warn!(
                    target: "cave_home_groups",
                    "a message of `notify.{}` did not reach `notify.{action}`: {error} — check \
                     how that is written in the group",
                    self.name
                );
            }
        }
    }

    /// Offer the action in `home`. Returns whether it does: one that is there
    /// already stays, because somebody waits for what comes that way.
    pub fn offer(self, home: &Home) -> bool {
        let name = self.name.clone();
        if home.services().has_service(NOTIFY, &name) {
            tracing::warn!(
                target: "cave_home_groups",
                "there is `notify.{name}` already, so the group of people with this name gets no \
                 messages; give it another `name`"
            );
            return false;
        }
        let own = Arc::new(self);
        let services = Arc::downgrade(home.services());
        let check = move |data: &Value| {
            let wrong = |why: &str| Err(HassError::ServiceValidationError(why.to_owned()));
            let Value::Object(fields) = data else {
                return wrong("a message needs a `message`");
            };
            if let Some(name) = fields.keys().find(|name| !FIELDS.contains(&name.as_str())) {
                return wrong(&format!("a message does not take `{name}`"));
            }
            if fields.get("message").is_none_or(Value::is_null) {
                return wrong("a message needs a `message`");
            }
            Ok(data.clone())
        };
        let handler = service_handler(move |call| {
            let (own, services) = (own.clone(), services.clone());
            async move {
                if let (Some(services), Value::Object(data)) = (services.upgrade(), &call.data) {
                    own.send(&services, data, &call.context).await;
                }
                Ok(None)
            }
        });
        let check = Arc::new(check);
        home.services()
            .register(NOTIFY, &name, handler, Some(check), SupportsResponse::None);
        true
    }
}

/// Take back the action `name`.
pub fn remove(home: &Home, name: &str) {
    home.services().remove(NOTIFY, name);
}

fn is_nothing(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::String(text) => text.is_empty(),
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.is_empty(),
        _ => false,
    }
}

/// What stands in a file, for whoever takes it.
fn value(node: &Node) -> Value {
    match &node.value {
        Given::Nothing => Value::Null,
        Given::List(items) => items.iter().map(value).collect(),
        Given::Fields(fields) => {
            let fields = fields
                .iter()
                .map(|field| (field.name.clone(), value(&field.value)));
            Value::Object(fields.collect())
        }
        Given::Text { text, plain: false } => json!(text),
        Given::Text { text, plain: true } => {
            let is = node.to_bool().map(Value::from);
            let whole = || text.parse::<i64>().map(Value::from);
            let number = || node.to_number().map(Value::from);
            let read = is.ok().or_else(|| whole().ok()).or_else(|| number().ok());
            read.unwrap_or_else(|| json!(text))
        }
    }
}
