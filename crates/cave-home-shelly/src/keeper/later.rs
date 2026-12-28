// SPDX-License-Identifier: Apache-2.0
//! Talking to a device of the second generation or later: over one line that
//! stays open, whoever has called.

use super::{End, Keeper, Known, until};
use crate::Trouble;
use crate::gen2::auth::{Digest, is_out_of_date};
use crate::gen2::known::{self, Info, mac_in};
use crate::gen2::line::{Failure, Line, Said};
use crate::gen2::things::PRESSES;
use crate::orders::{NotDone, Waiting};
use crate::places::News;
use crate::shown::Press;
use crate::thing::fields;
use crate::value::{Fields, at, is_yes, text};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::net::IpAddr;
use std::time::Duration;
use tokio::time::{Instant, sleep, timeout_at};

/// How many pages of components a device may have (`MAX_ITERATIONS` of
/// aioshelly).
const PAGES: usize = 128;

/// How much longer a valve behind a gateway takes to answer: it sleeps, and
/// looks now and then (`BLU_TRV_TIMEOUT`).
const VALVE: u32 = 6;

/// How many pages of effects a light may have.
const EFFECTS: usize = 16;

/// What a device says to a command for a circuit breaker that has tripped
/// (`RPC_ERROR_CODE_REMOTE_DISABLED`).
const TRIPPED: i64 = -110;

/// Before a device restarts that was told where the hub is, in milliseconds
/// (`update_outbound_websocket` of aioshelly).
const RESTART: u64 = 3500;

/// A talk over one line.
struct Talk {
    line: Line,
    /// Whether the device has called.
    is_call: bool,
    /// What the device calls itself, as soon as it has said it.
    id: Option<String>,
    digest: Option<Digest>,
    /// What is being read. What the device tells meanwhile goes in there.
    coming: Option<known::Known>,
    /// The number of the settings that were read last.
    revision: Option<u64>,
    /// When to read the settings again.
    read_at: Option<Instant>,
    /// When to ask it how it is.
    look_at: Instant,
    /// When to ask it how its blinds are.
    move_at: Option<Instant>,
    heard: Instant,
}

type Answer = Result<Value, Failure>;

impl Keeper {
    /// Talk to the device over `line` until something ends it. If it has
    /// called, `first` is the first thing it has said.
    pub(super) async fn later(&mut self, line: Line, first: Option<Said>) -> End {
        let now = Instant::now();
        let mut talk = Talk {
            line,
            is_call: first.is_some(),
            id: None,
            digest: None,
            coming: None,
            revision: None,
            read_at: None,
            look_at: now + self.pace().look,
            move_at: None,
            heard: now,
        };
        match self.converse(&mut talk, first).await {
            Ok(never) => match never {},
            Err(end) => end,
        }
    }

    async fn converse(&mut self, talk: &mut Talk, first: Option<Said>) -> Result<Infallible, End> {
        // Everything about itself, or something that has happened.
        let (status, event) = match first {
            Some(Said::Told { method, params }) if method == "NotifyFullStatus" => {
                (Some(params), None)
            }
            Some(Said::Told { method, params }) => (None, Some((method, params))),
            _ => (None, None),
        };
        self.catch_up(talk, status).await?;
        if let Some((method, params)) = event {
            self.hear(talk, &method, params)?;
        }
        loop {
            while let Some(waiting) = self.orders.next() {
                self.carry_out(talk, waiting).await?;
            }
            let now = Instant::now();
            let sleeps = self.sleeps().is_some();
            if talk.read_at.is_some_and(|at| at <= now) {
                self.read(talk, None).await?;
            } else if talk.move_at.is_some_and(|at| at <= now) {
                self.follow(talk).await?;
            } else if sleeps && talk.heard + self.pace().answer * 3 <= now {
                return Err(End::Asleep);
            } else if !sleeps && talk.look_at <= now {
                self.look(talk).await?;
            }
            let wake = if sleeps {
                talk.heard + self.pace().answer * 3
            } else {
                talk.look_at
            };
            let wake = [Some(wake), talk.read_at, talk.move_at]
                .into_iter()
                .flatten()
                .min();
            tokio::select! {
                biased;
                said = talk.line.next() => {
                    let said = said.ok_or(End::Trouble(Trouble::Silent))?;
                    if let Some((method, params)) = talk.told(said) {
                        self.hear(talk, &method, params)?;
                    }
                }
                () = self.orders.news() => {}
                Some(news) = self.seat.news.recv() => {
                    match news {
                        News::Called(line, said) if sleeps => {
                            return Err(End::Called(line, said));
                        }
                        News::Leave => return Err(End::Leave),
                        _ => {}
                    }
                }
                () = until(wake) => {}
            }
        }
    }

    /// Know everything about the device. If it is known already, and nothing
    /// but its state has changed, that is enough: every question costs a
    /// sensor some of its battery.
    async fn catch_up(&mut self, talk: &mut Talk, status: Option<Fields>) -> Result<(), End> {
        if let (Some(Known::Later(known)), Some(status)) = (&mut self.known, &status) {
            let news = Value::Object(status.clone());
            let revision = at(&news, &["sys", "cfg_rev"]).and_then(Value::as_u64);
            if revision.is_some() && revision == known.revisions().0 {
                known.is_wholly(status.clone());
                talk.id = Some(known.info.id.clone());
                talk.revision = revision;
                let mac = known.info.mac.clone();
                self.meets(&mac)?;
                self.show_later(talk)?;
                self.is_here();
                return Ok(());
            }
        }
        self.read(talk, status).await
    }

    /// Read everything the device knows about itself.
    async fn read(&mut self, talk: &mut Talk, status: Option<Fields>) -> Result<(), End> {
        talk.read_at = None;
        let said = self.need(talk, "Shelly.GetDeviceInfo", None).await?;
        let info = Info::read(&said).ok_or(End::Trouble(Trouble::Strange))?;
        if mac_in(&info.id).is_some_and(|mac| mac != info.mac) {
            return Err(End::Trouble(Trouble::Strange));
        }
        // At its address it is always there, unless it sleeps. Whoever has only
        // called is not sure to be this device.
        let rival = match self.meets(&info.mac) {
            Err(rival @ (End::Visits | End::Calls)) if !talk.is_call => Some(rival),
            other => {
                other?;
                None
            }
        };
        if !info.is_new_enough() {
            return Err(End::Trouble(Trouble::TooOld));
        }
        talk.id = Some(info.id.clone());
        // On a line it has opened itself it wants none.
        if talk.digest.is_none() && !talk.is_call {
            talk.digest = match (&info.realm, &self.password) {
                (Some(realm), Some(password)) => Some(Digest::new(realm, password)),
                // It is in the home without one, by its own calls.
                (Some(_), None) => {
                    return Err(rival.unwrap_or(End::Trouble(Trouble::NoPassword)));
                }
                (None, _) => None,
            };
        }
        if let Some(rival) = rival {
            let status = self.need(talk, "Shelly.GetStatus", None).await?;
            let sleeps = at(&status, &["sys", "wakeup_period"]).and_then(Value::as_u64);
            if sleeps.is_some_and(|period| period > 0) {
                return Err(rival);
            }
            self.claims(&info.mac).await?;
        }
        let config = self.need(talk, "Shelly.GetConfig", None).await?;
        let status = match status {
            Some(status) => Value::Object(status),
            None => self.need(talk, "Shelly.GetStatus", None).await?,
        };
        if !(config.is_object() && status["sys"].is_object()) {
            return Err(End::Trouble(Trouble::Strange));
        }
        let mut known = known::Known::new(info, fields(config), Fields::new());
        known.is_now(fields(status));
        let sleeps = known.sleeps().is_some();
        talk.coming = Some(known);
        // One that sleeps has no time for more, and has none.
        let has_all = sleeps || self.read_components(talk).await?;
        self.read_effects(talk).await?;
        let Some(mut known) = talk.coming.take() else {
            return Ok(());
        };
        if talk.is_call && !sleeps {
            // Only sensors with a battery find the hub by themselves. For all
            // others it is told an address, and they are asked there.
            return Err(if self.address.is_some() {
                End::Again
            } else {
                End::Asleep
            });
        }
        talk.revision = known.revisions().1;
        let mac = known.info.mac.clone();
        if let (Some(Known::Later(before)), false) = (&self.known, has_all) {
            known.keep_extra(before);
        }
        self.known = Some(Known::Later(known));
        self.show_later(talk)?;
        if has_all {
            // One that sleeps was not asked what else it has.
            self.shown.forget(&mac, !sleeps, |_, _| true)?;
        } else {
            // It has not said what else it has, so nothing of it is gone.
            talk.read_at = Some(Instant::now() + self.pace().look);
        }
        self.is_here();
        if sleeps {
            self.introduce(talk).await?;
        }
        talk.look_at = Instant::now() + self.pace().look;
        Ok(())
    }

    /// Read the components a household has made or paired, page by page.
    /// Returns whether this is all of them: only what a whole list leaves out is
    /// gone.
    async fn read_components(&mut self, talk: &mut Talk) -> Result<bool, End> {
        let mut count = 0;
        let mut revision = None;
        let (mut has_room, mut has_all) = (true, false);
        for _ in 0..PAGES {
            let params = json!({
                "dynamic_only": true, "include": ["status", "config"], "offset": count,
            });
            let answer = self
                .call(talk, "Shelly.GetComponents", Some(fields(params)))
                .await?;
            let page = match answer {
                Ok(page) => page,
                // Not every device has some. Another one is busy.
                Err(failure) => {
                    has_all = count == 0 && failure.is_unknown_method();
                    break;
                }
            };
            let Some(components) = page["components"].as_array() else {
                break;
            };
            // Somebody has changed something since the last page: this one is of
            // another list, in which each may have another place.
            let of = page["cfg_rev"].as_u64();
            if count > 0 && of != revision {
                break;
            }
            revision = of;
            let known = match (&mut talk.coming, &mut self.known) {
                (Some(coming), _) => coming,
                (None, Some(Known::Later(known))) => known,
                _ => break,
            };
            has_room &= known.learn(components);
            count += components.len();
            let total = page["total"].as_u64();
            let is_all = |count: usize| {
                total.is_some_and(|total| u64::try_from(count).is_ok_and(|count| count >= total))
            };
            // One that is on two pages stands for another one that was on none.
            has_all = is_all(known.extra.len());
            if components.is_empty() || is_all(count) {
                break;
            }
        }
        self.read_valves(talk).await?;
        Ok(has_all && has_room)
    }

    /// What the lights of a device can show, page by page.
    async fn read_effects(&mut self, talk: &mut Talk) -> Result<(), End> {
        let coming = talk.coming.as_ref();
        let id = coming.and_then(|coming| coming.parts("ledstrip").next());
        let Some(id) = id.map(|(id, _)| id) else {
            return Ok(());
        };
        let mut count = 0;
        for _ in 0..EFFECTS {
            let params = Some(fields(json!({"id": id, "offset": count})));
            let answer = self.call(talk, "LedStrip.ListAllEffects", params).await?;
            let Ok(page) = answer else {
                break;
            };
            let effects = page["effects"].as_array().map_or(&[][..], Vec::as_slice);
            if let Some(coming) = &mut talk.coming {
                coming.learn_effects(effects);
            }
            count += effects.len();
            let total = page["total"].as_u64().unwrap_or_default();
            if effects.is_empty() || u64::try_from(count).is_ok_and(|count| count >= total) {
                break;
            }
        }
        Ok(())
    }

    /// Whether the valves of radiators behind a gateway follow it, which only
    /// the valves themselves know.
    async fn read_valves(&mut self, talk: &mut Talk) -> Result<(), End> {
        let Some(coming) = &talk.coming else {
            return Ok(());
        };
        let valves: Vec<(u64, String)> = coming
            .parts("blutrv")
            .map(|(id, key)| (id, key.to_owned()))
            .collect();
        for (id, key) in valves {
            let params = Some(fields(json!({"id": id})));
            let answer = self.call(talk, "BluTrv.GetRemoteConfig", params).await?;
            let enable = answer
                .ok()
                .and_then(|said| at(&said, &["config", "trv:0", "enable"]).cloned());
            if let (Some(enable), Some(coming)) = (enable, &mut talk.coming) {
                coming.follows(&key, enable);
            }
        }
        Ok(())
    }

    /// Tell a sensor where the hub is, so that it calls when it wakes up. Home
    /// Assistant does the same (`_async_setup_outbound_websocket`).
    async fn introduce(&mut self, talk: &mut Talk) -> Result<(), End> {
        let has_no_hub = matches!(&self.known, Some(Known::Later(known)) if known.has_no_hub());
        let door = self.shared.visitors.zip(talk.line.own_address());
        let Some((port, own)) = door.filter(|_| has_no_hub && !talk.is_call) else {
            return Ok(());
        };
        let own = match own {
            IpAddr::V4(own) => own.to_string(),
            IpAddr::V6(own) => format!("[{own}]"),
        };
        let server = format!("ws://{own}:{port}/api/shelly/ws");
        let params = json!({"config": {"enable": true, "server": server, "ssl_ca": "*"}});
        let answer = self
            .call(talk, "Ws.SetConfig", Some(fields(params)))
            .await?;
        if answer.is_ok_and(|said| is_yes(&said, &["restart_required"])) {
            let params = Some(fields(json!({"delay_ms": RESTART})));
            let _ = self.call(talk, "Shelly.Reboot", params).await?;
        }
        Ok(())
    }

    /// Ask the device how it is: it may not have told everything, and it may
    /// not be there any more.
    async fn look(&mut self, talk: &mut Talk) -> Result<(), End> {
        let status = self.need(talk, "Shelly.GetStatus", None).await?;
        if let Some(Known::Later(known)) = &mut self.known {
            known.is_wholly(fields(status));
            if !known.extra.is_empty() {
                self.read_components(talk).await?;
            }
        }
        talk.look_at = Instant::now() + self.pace().look;
        self.has_news(talk)
    }

    /// Ask the device how its blinds are that move: it tells when they begin
    /// and end, and nothing in between.
    async fn follow(&mut self, talk: &mut Talk) -> Result<(), End> {
        talk.move_at = None;
        let moving = match &self.known {
            Some(Known::Later(known)) => known.moving(),
            _ => Vec::new(),
        };
        for id in moving {
            let params = Some(fields(json!({"id": id})));
            let status = self.call(talk, "Cover.GetStatus", params).await?;
            if let (Ok(status), Some(Known::Later(known))) = (status, &mut self.known) {
                known.is_wholly(Fields::from_iter([(format!("cover:{id}"), status)]));
            }
        }
        self.has_news(talk)
    }

    /// Have the home show what is known now.
    fn has_news(&mut self, talk: &mut Talk) -> Result<(), End> {
        let Some(Known::Later(known)) = &self.known else {
            return Ok(());
        };
        let revision = known.revisions().1;
        if revision != talk.revision && revision.is_some() {
            talk.revision = revision;
            self.read_soon(talk);
        }
        self.show_later(talk)
    }

    fn read_soon(&self, talk: &mut Talk) {
        talk.read_at = Some(Instant::now() + self.pace().settle);
    }

    fn show_later(&mut self, talk: &mut Talk) -> Result<(), End> {
        let Some(Known::Later(known)) = &self.known else {
            return Ok(());
        };
        if !known.moving().is_empty() && talk.move_at.is_none() {
            talk.move_at = Some(Instant::now() + self.pace().moving);
        }
        Ok(self.show()?)
    }

    /// The device has told something by itself.
    fn hear(&mut self, talk: &mut Talk, method: &str, mut params: Fields) -> Result<(), End> {
        params.remove("ts");
        self.apply(talk, method, params)?;
        self.has_spoken();
        Ok(())
    }

    fn apply(&mut self, talk: &mut Talk, method: &str, params: Fields) -> Result<(), End> {
        match method {
            "NotifyStatus" | "NotifyFullStatus" => {
                let take = if method == "NotifyFullStatus" {
                    known::Known::is_wholly
                } else {
                    known::Known::is_now
                };
                if let Some(coming) = &mut talk.coming {
                    take(coming, params.clone());
                }
                if let Some(Known::Later(known)) = &mut self.known {
                    take(known, params);
                    // What is not in the home is read first, and shown then.
                    if self.told.is_none() {
                        self.has_news(talk)?;
                    }
                }
                Ok(())
            }
            "NotifyEvent" => {
                let events = params.get("events").and_then(Value::as_array);
                for event in events.into_iter().flatten() {
                    self.happens(talk, event)?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn happens(&mut self, talk: &mut Talk, event: &Value) -> Result<(), End> {
        let what = text(event, &["event"]).unwrap_or_default();
        if ["component_added", "component_removed", "config_changed"].contains(&what) {
            self.read_soon(talk);
            return Ok(());
        }
        let kind = PRESSES.into_iter().find(|press| *press == what);
        let component = text(event, &["component"]).filter(|name| name.starts_with("input:"));
        let id = at(event, &["id"]).and_then(Value::as_u64);
        let Some(Known::Later(known)) = &self.known else {
            return Ok(());
        };
        let (Some(kind), Some(component), Some(id)) = (kind, component, id) else {
            return Ok(());
        };
        let press = Press {
            unique_id: format!("{}-{component}", known.info.mac),
            kind,
            channel: id.saturating_add(1),
            device: known.info.id.clone(),
            generation: 2,
        };
        Ok(self.shown.press(&press)?)
    }

    /// Have the device do what somebody waits for.
    async fn carry_out(&mut self, talk: &mut Talk, waiting: Waiting) -> Result<(), End> {
        let (method, params) = (waiting.order.to.clone(), waiting.order.params.clone());
        match self.call(talk, &method, Some(params)).await {
            Ok(Ok(_)) => waiting.hears(Ok(())),
            Ok(Err(failure)) => {
                tracing::debug!(
                    target: crate::LOG,
                    "{method} was not taken: {} ({})", failure.message, failure.code
                );
                let is_breaker = method.starts_with("CB.");
                waiting.hears(Err(if is_breaker && failure.code == TRIPPED {
                    NotDone::Tripped
                } else {
                    NotDone::NotTaken
                }));
            }
            Err(end) => {
                waiting.hears(Err(match end {
                    End::Trouble(Trouble::WrongPassword | Trouble::NoPassword) => NotDone::Password,
                    End::Trouble(Trouble::Locked) => NotDone::Busy,
                    _ => NotDone::NoAnswer,
                }));
                return Err(end);
            }
        }
        Ok(())
    }

    /// Ask for something that every device has.
    async fn need(
        &mut self,
        talk: &mut Talk,
        method: &str,
        params: Option<Fields>,
    ) -> Result<Value, End> {
        let answer = self.call(talk, method, params).await?;
        answer.map_err(|_| End::Trouble(Trouble::Strange))
    }

    /// Call a method of the device, and take what it tells while it thinks.
    async fn call(
        &mut self,
        talk: &mut Talk,
        method: &str,
        params: Option<Fields>,
    ) -> Result<Answer, End> {
        let mut within: Duration = self.pace().answer;
        if method.starts_with("BluT") {
            within *= VALVE;
        }
        let until = Instant::now() + within;
        let gone = || End::Trouble(Trouble::Silent);
        // It is asked once more with the password, once more if what the device
        // had given for that was out of date, and once more if it had too much to
        // do meanwhile: with software 2.0 it says that instead.
        let (mut asks, mut renews, mut waits) = (1, 1, 1);
        loop {
            if self.seat.is_to_leave() {
                return Err(End::Leave);
            }
            let auth = talk.digest.as_mut().and_then(Digest::next);
            let asking = talk.line.ask(method, params.clone(), auth, within);
            let id = asking.await.ok_or_else(gone)?;
            let answer = loop {
                let said = timeout_at(until, talk.line.next()).await;
                let said = said.ok().flatten().ok_or_else(gone)?;
                match said {
                    (_, Said::Answer(of, answer)) if of == id => break answer,
                    said => {
                        if let Some((method, params)) = talk.told(said) {
                            self.hear(talk, &method, params)?;
                        }
                    }
                }
            };
            talk.heard = Instant::now();
            let failure = match answer {
                Err(failure) if failure.code == 401 => failure,
                Err(failure) if failure.code == 429 && talk.digest.is_some() => {
                    if waits == 0 {
                        return Err(End::Trouble(Trouble::Locked));
                    }
                    waits -= 1;
                    // It has room for somebody again after two seconds.
                    sleep(self.pace().settle).await;
                    continue;
                }
                answer => return Ok(answer),
            };
            let digest = talk.digest.as_mut();
            let digest = digest.ok_or(End::Trouble(Trouble::NoPassword))?;
            let tries = if is_out_of_date(&failure.message) {
                &mut renews
            } else {
                &mut asks
            };
            if *tries == 0 || !digest.learn(&failure.message) {
                return Err(End::Trouble(Trouble::WrongPassword));
            }
            *tries -= 1;
            // From here on it has had the password.
            asks = 0;
        }
    }
}

impl Talk {
    /// What the device tells by itself. What somebody else says on its line is
    /// for nobody.
    fn told(&mut self, (from, said): (Option<String>, Said)) -> Option<(String, Fields)> {
        self.heard = Instant::now();
        let is_other = from.is_some() && self.id.is_some() && from != self.id;
        match said {
            Said::Told { method, params } if !is_other => Some((method, params)),
            _ => None,
        }
    }
}
