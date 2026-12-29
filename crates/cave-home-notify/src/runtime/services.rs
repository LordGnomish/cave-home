// SPDX-License-Identifier: Apache-2.0
//! The services of the home that write to phones: `notify.<person>`,
//! `notify.family` for everybody, and `notify.send_message`.
//!
//! They are those of Home Assistant (`components/notify`), with what
//! its app understands in `data`
//! (<https://companion.home-assistant.io/docs/notifications/notifications-basic/>,
//! <https://companion.home-assistant.io/docs/notifications/actionable-notifications/>),
//! so far as the ntfy app can show it. What it cannot show is left out, and
//! the log says so: a message is never held back because of its colour.

use super::board::Answer;
use super::limits::Limits;
use super::message::{Action, Attachment, Event, Message};
use super::pictures::Pictures;
use super::post::{Audience, Post};
use super::settings::{self, FAMILY, Person};
use super::{KEPT_FOR, LONGEST_MESSAGE, LONGEST_TITLE, accounts, actions, answers, now, secrets};
use crate::{DedupCache, Notification, Priority, RateLimiter, Topic};
use cave_home_automation::service::service_handler;
use cave_home_automation::state::valid_entity_id;
use cave_home_automation::{HassError, HassResult, SupportsResponse};
use cave_home_hub::{AreaEntry, Attributes, Home, NewEntity, Refused};
use futures_util::future::join_all;
use parking_lot::Mutex;
use reqwest::Url;
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Instant;
use time::OffsetDateTime;
use time::format_description::well_known::Iso8601;
use time::format_description::well_known::iso8601::{self, FormattedComponents};
use tokio::sync::{self, OnceCell, OwnedMutexGuard};

/// The domain of the services and of their entities.
const NOTIFY: &str = "notify";
const SEND_MESSAGE: &str = "send_message";
/// The platform of the entities.
const PLATFORM: &str = "cave_home_notify";

/// What Home Assistant's app does with this text in the place of a message:
/// it takes the one with the same tag away.
const CLEAR: &str = "clear_notification";

/// How many messages the home sends somebody one after the other. After that
/// there is one every five seconds.
const AT_ONCE: u32 = 60;
const EVERY: u64 = 5;

/// About how many things a phone cannot show there is a line in the log.
const MOST_LEFT_OUT: usize = 200;

/// A state is the time of the last message, as Python writes it.
const TIME: iso8601::EncodedConfig = iso8601::Config::DEFAULT
    .set_formatted_components(FormattedComponents::DateTime)
    .encode();

/// What a phone cannot do and nobody misses in the log: words about how a
/// message gets to a phone of Google or Apple.
const NO_MATTER: [&str; 6] = [
    "ttl",
    "channel",
    "group",
    "push",
    "importance",
    "action_data",
];

/// The way from the home to the phones.
pub struct Speaker {
    home: Home,
    post: Arc<Post>,
    pictures: Arc<Pictures>,
    /// How long after its message a button that asks again works.
    asks_again_for: u64,
    /// Where the phones find the hub.
    address: String,
    people: Vec<Listed>,
    /// The entity that stands for all of them.
    family: String,
    /// The time for the two below: nobody can set this clock.
    began: Instant,
    pace: Mutex<RateLimiter>,
    /// What was said lately, if the home is not to say it again.
    said: Option<Mutex<DedupCache>>,
    /// The number for the next message to several people.
    shared: AtomicU64,
    /// Whose turn it is, by person and tag, while somebody has it.
    turns: Mutex<BTreeMap<String, Arc<sync::Mutex<()>>>>,
    /// What the log has said about things a phone cannot show.
    left_out: Mutex<BTreeSet<String>>,
}

struct Listed {
    person: Person,
    entity: String,
}

/// What a call asks for.
#[derive(Debug, Clone)]
struct Wish {
    title: Option<String>,
    text: String,
    data: Map<String, Value>,
}

impl Speaker {
    /// Add the services and the entities of `people` to `home`. They work for
    /// as long as the speaker is there.
    pub fn begin(
        home: &Home,
        post: Arc<Post>,
        pictures: Arc<Pictures>,
        people: Vec<Person>,
        no_repeats_within: u64,
        limits: &Limits,
    ) -> Result<Arc<Self>, Refused> {
        let mut listed = Vec::new();
        for person in people {
            let entity = add(home, &person.id, &person.name)?;
            listed.push(Listed { person, entity });
        }
        let family = add(home, FAMILY, "Family")?;
        let speaker = Arc::new(Self {
            home: home.clone(),
            asks_again_for: limits.asks_again_for.as_secs(),
            post,
            address: pictures.address.clone(),
            pictures,
            people: listed,
            family,
            began: Instant::now(),
            pace: Mutex::new(RateLimiter::new(AT_ONCE, EVERY)),
            said: (no_repeats_within > 0).then(|| Mutex::new(DedupCache::new(no_repeats_within))),
            shared: AtomicU64::new(0),
            turns: Mutex::default(),
            left_out: Mutex::default(),
        });
        for listed in &speaker.people {
            speaker.register(&listed.person.id, Some(listed.person.id.clone()));
        }
        for name in [FAMILY, NOTIFY] {
            speaker.register(name, None);
        }
        speaker.register_send_message();
        for Listed { person, .. } in &speaker.people {
            let room = person.room.as_deref();
            if let Some(room) = room.filter(|room| speaker.room(room).is_none()) {
                tracing::warn!(
                    target: "cave_home_notify",
                    "there is no room `{room}` in your home yet — {} has the messages for it as \
                     soon as there is",
                    person.name
                );
            }
        }
        Ok(speaker)
    }

    /// `notify.<name>`, for the person `to` or for everybody.
    fn register(self: &Arc<Self>, name: &str, to: Option<String>) {
        let (speaker, service) = (Arc::downgrade(self), name.to_owned());
        let handler = service_handler(move |call| {
            let (speaker, to, service) = (speaker.clone(), to.clone(), service.clone());
            async move {
                let done = async {
                    let speaker = there(&speaker)?;
                    let wish = Wish::of(&call.data)?;
                    let to = match to {
                        Some(to) => vec![to],
                        None => speaker.targets(call.data.get("target"))?,
                    };
                    speaker.tell(&to, &wish).await
                };
                done.await.map_err(|why: String| invalid(&service, &why))?;
                Ok(None)
            }
        });
        let service = name.to_owned();
        let schema = move |data: &Value| -> HassResult<Value> {
            let known = ["message", "title", "target", "data"];
            checked(data, &known).map_err(|why| invalid(&service, &why))
        };
        let services = self.home.services();
        let schema = Some(Arc::new(schema) as _);
        services.register(NOTIFY, name, handler, schema, SupportsResponse::None);
    }

    /// `notify.send_message`, whose targets are entities.
    fn register_send_message(self: &Arc<Self>) {
        let speaker = Arc::downgrade(self);
        let handler = service_handler(move |call| {
            let speaker = speaker.clone();
            async move {
                let done = async {
                    let speaker = there(&speaker)?;
                    let wish = Wish::of(&call.data)?;
                    let to = speaker.entities(&call.data)?;
                    speaker.tell(&to, &wish).await
                };
                done.await.map_err(|why| invalid(SEND_MESSAGE, &why))?;
                Ok(None)
            }
        });
        let schema = |data: &Value| -> HassResult<Value> {
            let known = ["message", "title", "entity_id", "area_id", "exclude"];
            let checked = checked(data, &known).and_then(|data| {
                let is_given = |name| data.get(name).is_some_and(|value| !value.is_null());
                if is_given("entity_id") || is_given("area_id") {
                    Ok(data)
                } else {
                    Err("needs an `entity_id` or an `area_id`".to_owned())
                }
            });
            checked.map_err(|why| invalid(SEND_MESSAGE, &why))
        };
        let services = self.home.services();
        let schema = Some(Arc::new(schema) as _);
        services.register(
            NOTIFY,
            SEND_MESSAGE,
            handler,
            schema,
            SupportsResponse::None,
        );
    }

    /// Take the services away again.
    pub fn end(&self) {
        let ids = self.people.iter().map(|listed| listed.person.id.as_str());
        for service in ids.chain([FAMILY, NOTIFY, SEND_MESSAGE]) {
            self.home.services().remove(NOTIFY, service);
        }

        let entities = self.people.iter().map(|listed| listed.entity.as_str());
        for entity in entities.chain([self.family.as_str()]) {
            // A home that has stopped has said so already.
            let _ = self.home.set_available(entity, false);
        }
    }

    /// The people that `target` names, or everybody.
    fn targets(&self, target: Option<&Value>) -> Result<Vec<String>, String> {
        let Some(target) = target.filter(|target| !target.is_null()) else {
            return Ok(self.everybody());
        };
        let names = texts(target).ok_or("takes names for `target`")?;
        for name in &names {
            if self.people.iter().all(|listed| listed.person.id != *name) {
                return Err(format!("has nobody `{name}`"));
            }
        }
        Ok(once(names))
    }

    fn everybody(&self) -> Vec<String> {
        let ids = self.people.iter().map(|listed| listed.person.id.clone());
        ids.collect()
    }

    /// The people whose entities `data` names, or that are in the rooms it
    /// names. What is not there is left out, and the log names it, as with every
    /// service for entities.
    fn entities(&self, data: &Value) -> Result<Vec<String>, String> {
        let given = |name: &str| {
            let given = data.get(name).filter(|value| !value.is_null());
            let given = given.map(|value| {
                texts(value).ok_or_else(|| format!("takes one or more names for `{name}`"))
            });
            given.transpose().map(Option::unwrap_or_default)
        };
        let mut ids = given("entity_id")?;
        // `none` is the word for no room, as it is for no entity.
        for room in given("area_id")?.iter().filter(|room| *room != "none") {
            let there = self.in_room(room);
            if there.is_empty() {
                tracing::warn!(
                    target: "cave_home_notify",
                    "a message was for the room `{room}`, and none of your people is in it"
                );
            }
            ids.extend(there);
        }
        let mut people: Vec<String> = Vec::new();
        for id in ids {
            let id = id.to_lowercase();
            let person = self.people.iter().find(|listed| listed.entity == id);
            let more = match (id.as_str(), person) {
                ("all", _) => self.everybody(),
                ("none", _) => Vec::new(),
                (id, _) if id == self.family => self.everybody(),
                (_, Some(listed)) => vec![listed.person.id.clone()],
                (id, None) => {
                    tracing::warn!(
                        target: "cave_home_notify",
                        "a message was for `{id}`, and there is nobody with this name"
                    );
                    Vec::new()
                }
            };
            people.extend(more);
        }
        if let Some(exclude) = data.get("exclude") {
            let left_out = self.left_out_by(exclude)?;
            let was_for_somebody = !people.is_empty();
            people.retain(|person| !left_out.contains(person));
            if was_for_somebody && people.is_empty() {
                tracing::warn!(
                    target: "cave_home_notify",
                    "a message went to nobody: `exclude` leaves out everybody it was for"
                );
            }
        }
        Ok(once(people))
    }

    /// The people that `exclude` takes out of a target. Somebody who was to be left
    /// out and is told all the same would be worse than an error, so nothing in it
    /// is passed over but what is not there.
    fn left_out_by(&self, exclude: &Value) -> Result<Vec<String>, String> {
        let fields = exclude
            .as_object()
            .ok_or("takes names with values for `exclude`")?;
        let mut ids = Vec::new();
        for (name, value) in fields {
            let is_room = match name.as_str() {
                "entity_id" => false,
                "area_id" => true,
                _ => return Err(format!("cannot leave out a `{name}`")),
            };
            let given = match value {
                Value::Null => Vec::new(),
                Value::Array(items) => items.iter().collect(),
                one => vec![one],
            };
            for value in given {
                let Some(id) = value.as_str() else {
                    return Err(format!("takes one or more names for `{name}` in `exclude`"));
                };
                if !is_room {
                    if !valid_entity_id(id) {
                        return Err(format!("cannot leave out `{id}`, which is no entity"));
                    }
                    ids.push(id.to_owned());
                } else if id != "none" {
                    let there = self.in_room(id);
                    if there.is_empty() {
                        tracing::warn!(
                            target: "cave_home_notify",
                            "the room `{id}` was to be left out of a message, and none of your \
                             people is in it"
                        );
                    }
                    ids.extend(there);
                }
            }
        }
        let mut people = Vec::new();
        for id in ids {
            if id == self.family {
                people.extend(self.everybody());
            } else if let Some(listed) = self.people.iter().find(|it| it.entity == id) {
                people.push(listed.person.id.clone());
            } else {
                tracing::warn!(
                    target: "cave_home_notify",
                    "`{id}` was to be left out of a message, and there is nobody with this name"
                );
            }
        }
        Ok(people)
    }

    /// The room with the name or the id `room`.
    fn room(&self, room: &str) -> Option<AreaEntry> {
        let areas = self.home.areas();
        let has_name = |area: &AreaEntry| area.name.to_lowercase() == room.to_lowercase();
        areas
            .get(room)
            .or_else(|| areas.list().into_iter().find(has_name))
    }

    /// The entities of the people, and of the family, that are in the room `room`.
    fn in_room(&self, room: &str) -> Vec<String> {
        let entities = self.people.iter();
        let entities = entities.map(|listed| (&listed.entity, listed.person.room.as_deref()));
        let entities = entities.chain([(&self.family, None)]);
        let is_there = |(entity, from_file): &(&String, Option<&str>)| {
            let area = self.home.entities().area_of(entity);
            let area = area.or_else(|| self.room(from_file.as_deref()?));
            area.is_some_and(|area| area.id == room)
        };
        entities
            .filter(is_there)
            .map(|(entity, _)| entity.clone())
            .collect()
    }

    /// Give everybody in `to` the message, each their own. If one of them
    /// cannot have it, the others have it all the same.
    async fn tell(&self, to: &[String], wish: &Wish) -> Result<(), String> {
        let audience = if to.len() > 1 {
            Audience::Several(self.shared.fetch_add(1, Ordering::Relaxed))
        } else {
            Audience::One
        };
        let picture = OnceCell::new();
        let told = to
            .iter()
            .map(|person| self.tell_one(person, wish, audience, &picture));
        let told = join_all(told).await;
        if to.len() > 1 {
            for (person, told) in to.iter().zip(&told) {
                if let Err(why) = told {
                    tracing::error!(
                        target: "cave_home_notify",
                        "`{person}` did not get a message for several people: it {why} — look at \
                         the rule that sends it"
                    );
                }
            }
        }
        told.into_iter().collect::<Result<Vec<()>, String>>()?;
        if to.len() == self.people.len() {
            self.note(&self.family);
        }
        Ok(())
    }

    /// `picture` is that of the message, once the first of them needs it.
    async fn tell_one(
        &self,
        person: &str,
        wish: &Wish,
        audience: Audience,
        picture: &OnceCell<Option<Attachment>>,
    ) -> Result<(), String> {
        if !self.may_say(person, wish)? {
            tracing::info!(
                target: "cave_home_notify",
                "`{person}` was told the same a moment ago and is not told again"
            );
            return Ok(());
        }
        let picture = picture.get_or_init(|| self.picture(person, wish));
        // Together, so that nobody waits for longer than one picture takes.
        let (_turn, picture) = tokio::join!(self.turn(person, wish), picture);
        let (message, answers) = self.written(person, wish, picture.clone(), now())?;
        let published = self.post.publish_to(audience, message, answers).await;
        published.map_err(|_| "has no room for one more message".to_owned())?;
        if let Some(listed) = self.people.iter().find(|it| it.person.id == person) {
            self.note(&listed.entity);
        }
        Ok(())
    }

    /// What `person` is told with one tag goes out in the order in which it was said: the
    /// phone shows only the last, and one before it may still wait for its picture.
    async fn turn(&self, person: &str, wish: &Wish) -> Option<OwnedMutexGuard<()>> {
        let tag = self.data(person, wish).text("tag")?;
        let turn = {
            let mut turns = self.turns.lock();
            turns.retain(|_, turn| Arc::strong_count(turn) > 1);
            turns.entry(format!("{person} {tag}")).or_default().clone()
        };
        Some(turn.lock_owned().await)
    }

    /// The picture for `wish`, whose first reader is `person`.
    async fn picture(&self, person: &str, wish: &Wish) -> Option<Attachment> {
        let data = self.data(person, wish);
        if wish.text == CLEAR && data.text("tag").is_some() {
            return None;
        }
        let (field, camera) = match data.picture()? {
            Source::Elsewhere(url) => {
                return Some(Attachment::elsewhere("image".to_owned(), url));
            }
            Source::Camera(field, camera) => (field, camera),
        };
        match self.pictures.take(&camera).await {
            Ok(picture) => Some(picture),
            Err(why) => {
                data.leave_out(field, &cut(&why, 200));
                None
            }
        }
    }

    const fn data<'a>(&'a self, person: &'a str, wish: &'a Wish) -> Data<'a> {
        Data {
            fields: &wish.data,
            person,
            left_out: &self.left_out,
        }
    }

    /// Whether `person` is told `wish`, or was told the same a moment ago. What
    /// they are not told costs nothing, and what they cannot be told now was not
    /// said.
    ///
    /// # Errors
    /// They have had too many.
    fn may_say(&self, person: &str, wish: &Wish) -> Result<bool, String> {
        let tick = self.began.elapsed().as_secs();
        let topic = Topic::new(person).map_err(|error| error.to_string())?;
        let data = self.data(person, wish);
        let tag = data.text("tag");
        // What takes a message away has the same words for each of them.
        let is_clear = wish.text == CLEAR && tag.is_some();
        // The same words, louder, are another message.
        let name = tag.as_deref().map(sequence).unwrap_or_default() + "\0";
        let all = format!("{name}{}\0{}", wish.text, Value::Object(wish.data.clone()));
        let title = wish.title.clone().unwrap_or_default();
        let notification = Notification::new(topic, title, all, tick);
        let mut said = self.said.as_ref().map(Mutex::lock);
        if !is_clear
            && said
                .as_ref()
                .is_some_and(|said| said.is_repeat(&notification))
        {
            return Ok(false);
        }
        // What nobody may miss is counted by itself: a rule that runs in circles does not
        // hold it up. No person has a name with a space.
        let is_urgent = data.priority() == Some(Priority::Max);
        let pace = person.to_owned() + if is_urgent { " urgent" } else { "" };
        if !self.pace.lock().take(&pace, tick) {
            return Err(format!(
                "has too many messages for `{person}` at once; a rule may be running in circles"
            ));
        }
        if let Some(said) = &mut said {
            if tag.is_some() {
                // The phone does not show it any more.
                said.forget(|key| key.topic() == person && key.body().starts_with(&name));
            }
            if !is_clear {
                said.prune(tick);
                said.admit(&notification);
            }
        }
        drop(said);
        Ok(true)
    }

    /// The state of a notify entity is the time of its last message.
    fn note(&self, entity: &str) {
        if let Ok(time) = OffsetDateTime::now_utc().format(&Iso8601::<TIME>) {
            // As Python writes the zone.
            let _ = self
                .home
                .report(entity, &(time + "+00:00"), Attributes::new());
        }
    }

    /// The message for `person`, and what its buttons say.
    fn written(
        &self,
        person: &str,
        wish: &Wish,
        picture: Option<Attachment>,
        now: u64,
    ) -> Result<(Message, Vec<Answer>), String> {
        let id = || secrets::id().map_err(|error| format!("could not make up an id ({error})"));
        let data = self.data(person, wish);
        let tag = data.text("tag");
        let mut message = Message::new(id()?, Event::Message, person, now);
        message.expires = Some(now + KEPT_FOR);
        message.sequence_id = tag.as_deref().map(sequence);
        if wish.text == CLEAR && tag.is_some() {
            message.event = Event::MessageClear;
            return Ok((message, Vec::new()));
        }
        message.title = wish.title.as_deref().map(|title| cut(title, LONGEST_TITLE));
        message.text = Some(cut(&wish.text, LONGEST_MESSAGE));
        message.priority = data.priority().map(Priority::level);
        message.tags = data.tags();
        message.click = data.link(&["url", "clickAction", "click"]);
        message.icon = data.link(&["icon_url"]);
        message.attachment = picture;
        let mut said = Vec::new();
        for wanted in data.buttons() {
            let label = cut(&wanted.label, 100);
            let button = if let Some(url) = wanted.uri {
                Action {
                    id: id()?,
                    kind: "view".to_owned(),
                    label,
                    url,
                    ..Action::default()
                }
            } else {
                let made = answers::button(&self.address, label.clone());
                let (mut button, secret) = made.map_err(|error| error.to_string())?;
                // Who is asked again may want to look at the message once more.
                button.clear = !wanted.asks_again;
                let mut says = Map::new();
                says.insert("action".to_owned(), json!(wanted.name));
                says.insert("person".to_owned(), json!(person));
                for field in ["tag", "action_data"] {
                    if let Some(value) = wish.data.get(field) {
                        says.insert(field.to_owned(), value.clone());
                    }
                }
                said.push(Answer {
                    secret,
                    says: Value::Object(says),
                    asks: wanted.asks_again.then_some(label),
                    // Whoever was at the door then may be gone.
                    until: wanted.asks_again.then(|| now + self.asks_again_for),
                });
                button
            };
            message.actions.push(button);
        }
        data.tell_what_is_left_out();
        Ok((message, said))
    }
}

/// Add the entity `id` with the name `name`. Returns its entity id.
fn add(home: &Home, id: &str, name: &str) -> Result<String, Refused> {
    let entity = |name: &str| NewEntity {
        platform: PLATFORM.to_owned(),
        unique_id: id.to_owned(),
        domain: NOTIFY.to_owned(),
        name: name.to_owned(),
        device: None,
    };
    // The entity id is made of the first name it has, and is to be that of the
    // service.
    home.add_entity(entity(id), None)?;
    home.add_entity(entity(name), None)
}

fn there(speaker: &Weak<Speaker>) -> Result<Arc<Speaker>, String> {
    speaker
        .upgrade()
        .ok_or_else(|| "has ended: the messages of the home have stopped".to_owned())
}

/// The error for a call of `notify.<service>` that is none.
fn invalid(service: &str, why: &str) -> HassError {
    HassError::ServiceValidationError(format!("{NOTIFY}.{service} {why}"))
}

/// The data of a call, if it has a message and nothing that is not among
/// `known`.
fn checked(data: &Value, known: &[&str]) -> Result<Value, String> {
    let fields = data.as_object().ok_or("takes names with values")?;
    if let Some(name) = fields.keys().find(|name| !known.contains(&name.as_str())) {
        return Err(format!("does not take `{name}`"));
    }
    Wish::of(data)?;
    Ok(data.clone())
}

impl Wish {
    fn of(data: &Value) -> Result<Self, String> {
        let given = |name: &str| data.get(name).filter(|value| !value.is_null());
        let words = |name: &str| {
            let text = given(name)
                .map(|value| text(value).ok_or_else(|| format!("takes one text for `{name}`")));
            text.transpose()
        };
        Ok(Self {
            title: words("title")?.filter(|title| !title.is_empty()),
            text: words("message")?.ok_or("needs a `message`")?,
            data: match given("data") {
                None => Map::new(),
                Some(Value::Object(fields)) => fields.clone(),
                Some(_) => return Err("takes names with values for `data`".to_owned()),
            },
        })
    }
}

/// `value` as a text, the way Home Assistant makes one (`cv.string`).
fn text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(true) => Some("True".to_owned()),
        Value::Bool(false) => Some("False".to_owned()),
        Value::Null | Value::Array(_) | Value::Object(_) => None,
    }
}

/// The texts in a list, or in one with commas between them.
fn texts(value: &Value) -> Option<Vec<String>> {
    match value {
        Value::Array(items) => items.iter().map(text).collect(),
        value => {
            let text = text(value)?;
            let parts = text.split(',').map(str::trim);
            let parts = parts.filter(|part| !part.is_empty());
            Some(parts.map(str::to_owned).collect())
        }
    }
}

/// `names` in their order, each of them once.
fn once(names: Vec<String>) -> Vec<String> {
    let mut once: Vec<String> = Vec::with_capacity(names.len());
    for name in names {
        if !once.contains(&name) {
            once.push(name);
        }
    }
    once
}

/// `text`, or as much of it as `most` bytes hold.
fn cut(text: &str, most: usize) -> String {
    const DOTS: &str = "…";
    if text.len() <= most {
        return text.to_owned();
    }
    let end = most - DOTS.len();
    let end = (0..=end)
        .rfind(|end| text.is_char_boundary(*end))
        .unwrap_or(0);
    format!("{}{DOTS}", &text[..end])
}

/// The name of the message with `tag`, which an address has to hold.
fn sequence(tag: &str) -> String {
    if Topic::new(tag).is_ok() {
        tag.to_owned()
    } else {
        let mut name = accounts::sha256(tag.as_bytes());
        name.truncate(32);
        name
    }
}

/// Whether `given` asks for the second question. Only a clear no does not: a question too
/// many is better than a door that one tap opens.
fn is_wanted(given: Option<&Value>) -> bool {
    const NO: [&str; 5] = ["false", "no", "off", "0", ""];
    let given = given.filter(|given| !given.is_null());
    given.is_some_and(|given| {
        text(given).is_none_or(|it| !NO.contains(&it.trim().to_lowercase().as_str()))
    })
}

/// A button somebody wants with a message.
struct Button {
    /// What it is called in a rule.
    name: String,
    /// What stands on it.
    label: String,
    /// The address it opens if it does not answer.
    uri: Option<String>,
    asks_again: bool,
}

/// Where the picture of a message is.
enum Source {
    /// At this address.
    Elsewhere(String),
    /// What this camera sees now, and the field that names it.
    Camera(&'static str, String),
}

/// The camera whose picture Home Assistant has at the path `path`.
fn camera_at(path: &str) -> Option<String> {
    let camera = path.strip_prefix("/api/camera_proxy/")?;
    is_camera(camera).then(|| camera.to_owned())
}

fn is_camera(id: &str) -> bool {
    id.starts_with("camera.") && id.len() <= 255 && valid_entity_id(id)
}

/// What a call has in `data`.
struct Data<'w> {
    fields: &'w Map<String, Value>,
    /// Whose message it is.
    person: &'w str,
    left_out: &'w Mutex<BTreeSet<String>>,
}

impl Data<'_> {
    /// Say that a message has gone without its `name`, once for each reason:
    /// a rule sends the same every day.
    fn leave_out(&self, name: &str, why: &str) {
        let mut left_out = self.left_out.lock();
        if left_out.len() >= MOST_LEFT_OUT || !left_out.insert(format!("{name}: {why}")) {
            return;
        }
        drop(left_out);
        tracing::warn!(
            target: "cave_home_notify",
            "a message for `{}` went out without its `{name}`: {why} — look at the rule that \
             sends it (this is said once)",
            self.person
        );
    }

    fn text(&self, name: &str) -> Option<String> {
        let text = text(self.fields.get(name)?)?;
        (!text.is_empty()).then_some(text)
    }

    /// Whether it is to come through the quiet hours of the phone: the channel of
    /// an Android phone for that, or a critical sound or level of an iPhone.
    fn is_alarm(&self) -> bool {
        let channel = self.text("channel");
        let push = self.fields.get("push").unwrap_or(&Value::Null);
        let is_critical = match &push["sound"]["critical"] {
            Value::Bool(is) => *is,
            Value::Number(number) => number.as_f64().is_some_and(|number| number > 0.0),
            _ => false,
        };
        is_critical
            || push["interruption-level"] == "critical"
            || matches!(
                channel.as_deref(),
                Some("alarm_stream" | "alarm_stream_max")
            )
    }

    /// The first word there is for how urgent it is: that of ntfy or of an
    /// Android phone, and that of an iPhone. An alarm is one whatever else is said:
    /// `priority: high` stands beside it for the way to the phone.
    fn priority(&self) -> Option<Priority> {
        if self.is_alarm() {
            return Some(Priority::Max);
        }
        let level = self
            .fields
            .get("push")
            .and_then(|push| push.get("interruption-level"));
        let words = [
            ("priority", self.text("priority")),
            ("importance", self.text("importance")),
            ("push", level.and_then(text)),
        ];
        let (name, word) = words
            .into_iter()
            .find_map(|(name, word)| Some((name, word?)))?;
        let priority = match word.to_lowercase().as_str() {
            "normal" | "active" => Some(Priority::Default),
            "passive" => Some(Priority::Low),
            "time-sensitive" => Some(Priority::High),
            word => settings::priority(word),
        };
        if priority.is_none() {
            let why = format!("`{}` is no priority", cut(&word, 40));
            self.leave_out(name, &why);
        }
        priority
    }

    fn tags(&self) -> Vec<String> {
        let Some(given) = self.fields.get("tags") else {
            return Vec::new();
        };
        let tags = given.as_number().map_or_else(|| texts(given), |_| None);
        let tags = tags.filter(|tags| tags.iter().map(String::len).sum::<usize>() <= 512);
        tags.unwrap_or_else(|| {
            self.leave_out("tags", "it takes a few short words");
            Vec::new()
        })
    }

    /// The first address there is under one of `names`.
    fn link(&self, names: &[&str]) -> Option<String> {
        let (name, link) = names
            .iter()
            .find_map(|name| Some((*name, self.text(name)?)))?;
        if link.len() <= 2048 && Url::parse(&link).is_ok() {
            return Some(link);
        }
        self.leave_out(name, "it takes a whole address, with `https://`");
        None
    }

    /// The picture: `image`, or the camera an iPhone would show live.
    fn picture(&self) -> Option<Source> {
        if let Some(image) = self.text("image") {
            if let Some(camera) = camera_at(&image) {
                return Some(Source::Camera("image", camera));
            }
            if image.starts_with('/') {
                let why = "of the paths of your home it takes only `/api/camera_proxy/` with a \
                           camera behind it, such as `camera.front_door`";
                self.leave_out("image", why);
                return None;
            }
            return self.link(&["image"]).map(Source::Elsewhere);
        }
        let camera = self.text("entity_id")?;
        is_camera(&camera).then_some(Source::Camera("entity_id", camera))
    }

    /// The buttons.
    fn buttons(&self) -> Vec<Button> {
        let Some(given) = self.fields.get("actions") else {
            return Vec::new();
        };
        let Some(given) = given.as_array() else {
            self.leave_out("actions", "it takes a list of buttons");
            return Vec::new();
        };
        let mut buttons = Vec::new();
        for button in given {
            let part = |name: &str| button.get(name).and_then(text).filter(|it| !it.is_empty());
            let Some(name) = part("action") else {
                self.leave_out("actions", "a button needs an `action`");
                continue;
            };
            if name == "REPLY" || part("behavior").is_some_and(|it| it == "textInput") {
                self.leave_out("actions", "nobody can type an answer; it is a button only");
            }
            let label = part("title").unwrap_or_else(|| name.clone());
            let uri = part("uri").or_else(|| part("url"));
            let uri = uri.filter(|uri| uri.len() <= 2048 && Url::parse(uri).is_ok());
            if name == "URI" && uri.is_none() {
                self.leave_out(
                    "actions",
                    "a button `URI` needs a whole address as its `uri`",
                );
                continue;
            }
            let asks_again = is_wanted(button.get("authenticationRequired"));
            buttons.push(Button {
                name,
                label,
                uri,
                asks_again,
            });
        }
        if buttons.len() > actions::MOST {
            self.leave_out("actions", "a message has at most three buttons");
            buttons.truncate(actions::MOST);
        }
        buttons
    }

    /// Say what nobody has looked at.
    fn tell_what_is_left_out(&self) {
        const KNOWN: [&str; 9] = [
            "tag",
            "tags",
            "priority",
            "url",
            "clickAction",
            "click",
            "icon_url",
            "image",
            "actions",
        ];
        for name in self.fields.keys() {
            if name == "entity_id" && self.text(name).is_some_and(|id| is_camera(&id)) {
                continue;
            }
            if !KNOWN.contains(&name.as_str()) && !NO_MATTER.contains(&name.as_str()) {
                self.leave_out(&cut(name, 40), "the app on the phone cannot show it");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_cut_between_letters() {
        assert_eq!(cut("short", 5), "short");
        assert_eq!(cut("äöüä", 7), "äö…");
        assert_eq!(cut("äöüä", 6), "ä…");
    }

    #[test]
    fn a_tag_becomes_a_name() {
        assert_eq!(sequence("laundry-1"), "laundry-1");
        assert_eq!(sequence("the laundry").len(), 32);
        assert_ne!(sequence("a b"), sequence("a c"));
    }
}
