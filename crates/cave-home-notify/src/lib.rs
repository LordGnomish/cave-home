// SPDX-License-Identifier: Apache-2.0
//! `cave-home-notify` — the messages of the home on the phones of the family
//! (ADR-021).
//!
//! "The washing machine is done": a rule sends a message, and the phones show
//! it within a second. They use the free app of [ntfy](https://ntfy.sh), which
//! is told the address of the hub, and nobody else's service is in between.
//!
//! - The decisions, which need no network, no disk and no clock: who gets what
//!   ([`route`](mod@route)), who may read and write ([`access`]), how often
//!   ([`throttle`]), how urgent it is ([`priority`]), and the words for that
//!   ([`label`]). Without the feature `runtime` they are all there is.
//! - [`Notifications`]: the server that the app talks to, the accounts, the
//!   services of the home and the other ways out.
//!
//! `cave-home run` starts the messages when there is a `notifications.yaml` in
//! the data folder. The example `messages` starts nothing else:
//! `cargo run -p cave-home-notify --example messages -- <folder>`.
//!
//! # What a family does
//!
//! 1. Write `notifications.yaml` into the data folder:
//!
//! ```
//! # #[cfg(feature = "runtime")] {
//! let text = r#"
//! ## Where the phones find the hub. Type the same into the app.
//! address: http://192.0.2.10:2586
//! people:
//!   - name: Anna
//!   - name: Ben
//!     room: Upstairs               # has the messages for this room
//!     also:
//!       - bens_mail                # everything, and
//!       - way: cabin               # this only if it is urgent
//!         from_priority: high
//! programs: [doorbell_camera]
//! topics:
//!   - name: camera
//!     read: family                 # or names, or everybody
//!     write: doorbell_camera
//! other_ways:
//!   - name: bens_mail
//!     type: email
//!     server: mail.example.org
//!     user: hub@example.org
//!     from: Our home <hub@example.org>
//!     to: ben@example.net
//!   - name: cabin
//!     type: ntfy                   # or webhook
//!     address: https://ntfy.example.net/cabin
//! "#;
//! assert!(cave_home_notify::Settings::from_text(text).is_ok());
//!
//! let problems = cave_home_notify::Settings::from_text(&text.replace("Ben", "Anna"));
//! let problems = problems.err().unwrap_or_default();
//! assert_eq!(problems[0].to_string(), "line 6: the name `anna` is taken in line 5");
//! # }
//! ```
//!
//! 2. Write the passwords for the other ways into `notifications-secrets.yaml`,
//!    a line `bens_mail: "…"` for each, and run `chmod 600` on it.
//! 3. Start the hub, and type the name and the password from
//!    `notifications-sign-in.txt` into the app on each phone. Then add the
//!    topic with the same name (`anna`), and delete the file.
//!
//! # What a rule does
//!
//! | service | for |
//! |---|---|
//! | `notify.<person>` | one person, by their name in small letters |
//! | `notify.family`, `notify.notify` | everybody, or the people in `target` |
//! | `notify.send_message` | the entities in `entity_id`: `notify.<person>`, `notify.family`; and those in the rooms in `area_id`, as `room` in `notifications.yaml` says; without those in `exclude`, which has the same two fields |
//!
//! They take what those of Home Assistant take. In `data` a person can
//! have: `priority` (1 to 5, or `min`, `low`, `default`, `high`, `max`),
//! `importance` or `push: {interruption-level: …}`; `tag`, with which a message
//! takes the place of the last one with the same, and which the message
//! `clear_notification` takes away; `tags`; `url` or `clickAction`; `image` and
//! `icon_url`, both whole addresses; and up to three `actions`. What the app
//! cannot show is left out, and the log says so once: the message goes out all
//! the same.
//!
//! `image` can also be a camera of the home, `/api/camera_proxy/camera.front_door`,
//! and so can `entity_id: camera.front_door`. The camera takes one picture for the
//! message, and [`Notifications::pictures_from`] says with what. The message waits
//! five seconds for it and comes without it then. What is said later with the same
//! `tag` comes after it. The picture is in the memory of the hub only: never on its
//! disk, and on none of the other ways. Its address ends after three hours, or when
//! the hub starts anew. Until then whoever has the message can fetch it.
//!
//! What nobody may miss, such as smoke, water or the alarm of the house, has the
//! priority 5, which is also what `channel: alarm_stream`,
//! `push: {sound: {critical: 1}}` and `push: {interruption-level: critical}` mean.
//! The app rings for longer then. It comes through the quiet hours (`Do Not
//! Disturb`) of an Android phone if its owner allows that for the priority 5 in the
//! settings of the app: the hub cannot do it for them, so try it once.
//!
//! A button with an `action` and a `title` answers: when it is pressed the
//! event `mobile_app_notification_action` is fired with the `action`, the `tag`
//! and the `action_data` of the message, and with the `person` who pressed it.
//! It works for as long as the message is kept, also after a restart. A button
//! with a `uri` opens that.
//!
//! Give `authenticationRequired: true` to every button that opens a door or
//! switches something off that watches the house. On an iPhone with the app of Home
//! Assistant it asks for the code of the phone. The ntfy app cannot, so the phone
//! gets a question, `Open the door?`, with a button of its own: only that one fires
//! the event, once, and for two minutes. The first button asks for ten minutes after
//! its message: whoever rang an hour ago is not at the door any more. Without the
//! word, or with `false` behind it, one tap is enough, and the hub cannot know what a
//! rule makes of it.
//!
//! ```yaml
//! - action: notify.family
//!   data:
//!     message: "The window is open and it rains"
//!     data:
//!       actions:
//!         - action: I_GO
//!           title: "I close it"
//! - wait_for_trigger:
//!     - trigger: event
//!       event_type: mobile_app_notification_action
//!       event_data:
//!         action: I_GO
//! ```
//!
//! If two people have the same way in `also`, a message to both goes there once,
//! as the message of the first of them.
//!
//! With `no_repeats_within: 60` in `notifications.yaml` the home does not say the
//! same to the same person twice within 60 seconds. The same is: the same words
//! with the same `data`, so what becomes more urgent is said again. With a `tag`
//! it is said again as well as soon as something else was said with this tag, or
//! it was taken away: the phone does not show it any more.
//!
//! # Who can read what
//!
//! Each person reads and writes on their own topic, and `topics` says the rest.
//! Nothing else is open, and whoever may not read a topic is not told whether
//! it exists. Passwords are kept as Argon2id hashes, tokens as SHA-256 hashes.
//! All files but `notifications.yaml` can be read only by the user the hub runs
//! as. Whoever has a message can press its buttons.
//!
//! The app talks to the hub without encryption unless there is a proxy with a
//! certificate before it. In the home that means: whoever is in the Wi-Fi and
//! knows how can listen in. From outside, use a VPN or such a proxy, and never
//! open the port itself to the internet.
//!
//! # iPhones
//!
//! An iPhone does not let an app wait for messages. Only a server that Apple
//! knows can wake it, and for the ntfy app that is `ntfy.sh`. Without it a
//! message shows up when the phone looks by itself, which can take hours.
//!
//! `upstream-base-url: https://ntfy.sh` in `notifications.yaml` has the hub ask
//! that server to wake the phones. It is off unless somebody writes it there,
//! because it tells somebody outside something. For each message the people who
//! run `ntfy.sh` learn:
//!
//! - that there is one, and when;
//! - the id of the message, a random text;
//! - a code made of the address of the hub and the name of the topic (SHA-256).
//!   They cannot read either from it, but somebody who guesses both can check
//!   the guess;
//! - the internet address of the home.
//!
//! They pass the code and the id on to Google and Apple, which wake the phones.
//! Nobody of them learns what the message says or who it is for: the phone
//! fetches it from the hub, so it has to reach the hub. The address in
//! `notifications.yaml` and the one in the app have to be the same, letter by
//! letter, or the code is another one.
//!
//! # Limits
//!
//! [`Limits`] has them all with their default values. A topic keeps its
//! messages for twelve hours, at most 500 of them and 1 MiB, and loses only its
//! own. A message has 4096 bytes. The home sends somebody 60 messages at once
//! and then one every five seconds. Those with the priority 5 are counted by
//! themselves, so that a rule that runs in circles holds up no alarm.
//!
//! What goes out by other ways is kept on the disk for twelve hours, 200
//! messages for each way, and tried again after 5 seconds, then 10, up to ten
//! minutes. The log says when it does not work, when it works again, and which
//! message was given up. A message can arrive more than once when the hub stops while it
//! is on its way, or when a receiver takes long to say that it has it. The others
//! wait for that for up to 25 seconds.
//!
//! On another server for the app, a message does not go out any more when a newer
//! one with the same `tag` has, or when it was taken away here. What is there
//! already is not taken away there.
//!
//! # The decisions alone
//!
//! ```
//! use cave_home_notify::{
//!     route, Channel, Lang, Notification, Priority, Subscriber, Topic,
//! };
//!
//! // A water-leak alert published to the "kitchen-leak" channel.
//! let leak = Topic::new("kitchen-leak").unwrap();
//! let alert = Notification::new(leak.clone(), "Water leak", "Under the sink", 0)
//!     .with_priority(Priority::High);
//!
//! // Mum wants anything on this channel by push; a quiet logger only takes
//! // urgent things over a webhook.
//! let subs = [
//!     Subscriber::new("mum", leak.clone(), Priority::Low, [Channel::Push]),
//!     Subscriber::new("logger", leak, Priority::Max, [Channel::Webhook]),
//! ];
//!
//! let plan = route(&alert, &subs);
//! // Mum is told; the logger's Max floor filters this High alert out.
//! assert_eq!(plan.recipients(), vec!["mum"]);
//!
//! // The household reads plain words, never a priority number.
//! assert_eq!(alert.render(Lang::En), "Important: Water leak — Under the sink");
//! ```

pub mod access;
pub mod label;
pub mod notification;
pub mod priority;
pub mod route;
#[cfg(feature = "runtime")]
mod runtime;
pub mod throttle;
pub mod topic;

pub use access::{Access, Who};
pub use label::Lang;
pub use notification::{Attachment, ClickAction, DedupKey, Notification, Tick};
pub use priority::Priority;
pub use route::{Channel, Delivery, DeliveryPlan, Subscriber, route};
#[cfg(feature = "runtime")]
pub use runtime::{
    ACCOUNTS_FILE, AccountsError, Limits, MESSAGES_FILE, Notifications, NotifyError, Problem,
    SECRETS_FILE, SETTINGS_FILE, SIGN_IN_FILE, Settings, SettingsError, SignIn, TakePicture,
};
pub use throttle::{DedupCache, RateLimiter};
pub use topic::{Topic, TopicError};
