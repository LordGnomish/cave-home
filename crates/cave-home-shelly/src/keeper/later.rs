// SPDX-License-Identifier: Apache-2.0
//! Talking to a device of the second generation or later: over one line that
//! stays open, whoever has called.

use super::{End, Keeper, Known, until};
use crate::Trouble;
use crate::gen2::auth::Digest;
use crate::gen2::known::{self, Info, mac_in};
use crate::gen2::line::{Failure, Line, Said};
use crate::gen2::things::{self, PRESSES};
use crate::orders::{NotDone, Waiting};
use crate::places::News;
use crate::shown::Press;
use crate::thing::fields;
use crate::value::{Fields, at, is_yes, text};
use serde_json::{Value, json};
use std::convert::Infallible;
use std::net::IpAddr;
use std::time::Duration;
use tokio::time::{Instant, timeout_at};

/// How many pages of components a device may have (`MAX_ITERATIONS` of
/// aioshelly has ten).
const PAGES: usize = 20;

/// How much longer a valve behind a gateway takes to answer: it sleeps, and
/// looks now and then (`BLU_TRV_TIMEOUT`).
const VALVE: u32 = 6;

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
                    if let (News::Called(line, said), true) = (news, sleeps) {
                        return Err(End::Called(line, said));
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
                known.is_now(status.clone());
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
        self.meets(&info.mac)?;
        if !info.is_new_enough() {
            return Err(End::Trouble(Trouble::TooOld));
        }
        talk.id = Some(info.id.clone());
        if talk.digest.is_none() {
            talk.digest = match (&info.realm, &self.password) {
                (Some(realm), Some(password)) => Some(Digest::new(realm, password)),
                // On a line it has opened itself it wants none.
                (Some(_), None) if !talk.is_call => {
                    return Err(End::Trouble(Trouble::NoPassword));
                }
                _ => None,
            };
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
        if !sleeps {
            self.read_components(talk).await?;
        }
        let Some(known) = talk.coming.take() else {
            return Ok(());
        };
        if talk.is_call && !sleeps && self.address.is_none() {
            // Only sensors with a battery find the hub by themselves. For all
            // others it is told an address, and nobody can say to be them.
            return Err(End::Asleep);
        }
        talk.revision = known.revisions().1;
        let mac = known.info.mac.clone();
        self.known = Some(Known::Later(known));
        self.show_later(talk)?;
        self.shown.forget(&mac, |_, _| true)?;
        self.is_here();
        if sleeps {
            self.introduce(talk).await?;
        }
        talk.look_at = Instant::now() + self.pace().look;
        Ok(())
    }

    /// Read the components a household has made or paired, page by page.
    async fn read_components(&mut self, talk: &mut Talk) -> Result<(), End> {
        let mut count = 0;
        for _ in 0..PAGES {
            let params = json!({
                "dynamic_only": true, "include": ["status", "config"], "offset": count,
            });
            let answer = self
                .call(talk, "Shelly.GetComponents", Some(fields(params)))
                .await?;
            // Not every device has some.
            let Ok(page) = answer else {
                break;
            };
            let components = page["components"].as_array().cloned().unwrap_or_default();
            let known = match (&mut talk.coming, &mut self.known) {
                (Some(coming), _) => coming,
                (None, Some(Known::Later(known))) => known,
                _ => break,
            };
            known.learn(&components);
            count += components.len();
            let total = page["total"].as_u64().unwrap_or_default();
            if components.is_empty() || u64::try_from(count).is_ok_and(|count| count >= total) {
                break;
            }
        }
        self.read_valves(talk).await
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
                coming.config[&key]["enable"] = enable;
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
            known.is_now(fields(status));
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
                known.is_now(Fields::from_iter([(format!("cover:{id}"), status)]));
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
        if revision != talk.revision {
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
        let address = self.address.as_ref().map(ToString::to_string);
        let things = things::things(known, address.as_deref(), self.shown.language);
        Ok(self.shown.show(things)?)
    }

    /// The device has told something by itself.
    fn hear(&mut self, talk: &mut Talk, method: &str, mut params: Fields) -> Result<(), End> {
        self.heard = Instant::now();
        params.remove("ts");
        match method {
            "NotifyStatus" | "NotifyFullStatus" => {
                if let Some(coming) = &mut talk.coming {
                    coming.is_now(params.clone());
                }
                if let Some(Known::Later(known)) = &mut self.known {
                    known.is_now(params);
                    self.has_news(talk)?;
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
            Ok(Ok(_)) => waiting.is_done(Ok(())),
            Ok(Err(failure)) => {
                tracing::debug!(
                    target: crate::LOG,
                    "{method} was not taken: {} ({})", failure.message, failure.code
                );
                waiting.is_done(Err(NotDone::NotTaken));
            }
            Err(end) => {
                waiting.is_done(Err(match end {
                    End::Trouble(Trouble::WrongPassword | Trouble::NoPassword) => NotDone::Password,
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
        // Once more with the password.
        for _ in 0..2 {
            let auth = talk.digest.as_mut().and_then(Digest::next);
            let had_password = auth.is_some();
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
                answer => return Ok(answer),
            };
            let digest = talk.digest.as_mut();
            let digest = digest.ok_or(End::Trouble(Trouble::NoPassword))?;
            if !digest.learn(&failure.message) {
                break;
            }
            // An old number of the device is as good as none.
            let _ = had_password;
        }
        Err(End::Trouble(Trouble::WrongPassword))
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
