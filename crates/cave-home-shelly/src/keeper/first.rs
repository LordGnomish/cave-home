// SPDX-License-Identifier: Apache-2.0
//! Talking to a device of the first generation: it is asked over HTTP and
//! tells of changes in messages of its own.

use super::{End, Hello, Keeper, Known, until};
use crate::gen1::known::{self, Info, blocks};
use crate::gen1::{coap, things};
use crate::net::{NoAnswer, ask, escaped};
use crate::orders::{NotDone, Waiting};
use crate::places::News;
use crate::shown::Press;
use crate::thing;
use crate::value::plain;
use crate::{Address, Trouble};
use cave_home_hub::Refused;
use serde_json::Value;
use std::convert::Infallible;
use tokio::time::Instant;

/// When something is to be done.
struct Plan {
    /// Ask how it is.
    look_at: Option<Instant>,
    /// Read the settings again.
    read_at: Option<Instant>,
    /// When it has told something by itself.
    told: Option<Instant>,
    /// The number of its settings that were read last.
    revision: Option<u64>,
    /// Whether it has not answered the last time.
    in_doubt: bool,
}

impl Keeper {
    /// Talk to the device at `address`, which has said `hello`, until something
    /// ends it.
    pub(super) async fn first(&mut self, address: &Address, hello: &Hello) -> End {
        match self.attend(address, hello).await {
            Ok(never) => match never {},
            Err(end) => end,
        }
    }

    async fn attend(&mut self, address: &Address, hello: &Hello) -> Result<Infallible, End> {
        let info = Info::read(hello).ok_or(End::Trouble(Trouble::Strange))?;
        // Before it is told a password: another device may be there now.
        self.meets(&info.mac)?;
        if !info.is_new_enough() {
            return Err(End::Trouble(Trouble::TooOld));
        }
        if info.is_locked && self.password.is_none() {
            return Err(End::Trouble(Trouble::NoPassword));
        }
        self.read_first(address, info).await?;
        let mut plan = Plan {
            look_at: None,
            read_at: None,
            told: None,
            revision: self.revision(),
            in_doubt: false,
        };
        self.look_later(&mut plan);
        loop {
            while let Some(waiting) = self.orders.next() {
                self.do_first(address, waiting, &mut plan).await?;
            }
            let now = Instant::now();
            if self.is_late(now) {
                return Err(End::Trouble(Trouble::Silent));
            }
            if plan.read_at.is_some_and(|at| at <= now) {
                plan.read_at = None;
                self.read_again(address, &mut plan).await?;
            } else if plan.look_at.is_some_and(|at| at <= now) {
                self.look_first(address, &mut plan).await?;
            }
            let wake = [plan.look_at, plan.read_at, self.deadline()];
            let wake = wake.into_iter().flatten().min();
            tokio::select! {
                biased;
                Some(news) = self.seat.news.recv() => {
                    if let News::Told(said) = news {
                        self.hears_first(&said, &mut plan)?;
                    }
                }
                () = self.orders.news() => {}
                () = until(wake) => {}
            }
        }
    }

    fn revision(&self) -> Option<u64> {
        match &self.known {
            Some(Known::First(known)) => known.revision(),
            _ => None,
        }
    }

    /// Read everything the device says about itself.
    async fn read_first(&mut self, address: &Address, info: Info) -> Result<(), End> {
        let settings = self.get(address, "/settings").await?;
        let status = self.get(address, "/status").await?;
        let description = self.get(address, "/cit/d").await?;
        let blocks = blocks(&description).ok_or(End::Trouble(Trouble::Strange))?;
        let mac = info.mac.clone();
        let mut known = known::Known::new(info, settings, status.clone(), blocks);
        if let Some(Known::First(before)) = &self.known {
            known.keep(before);
        }
        known.learn(status);
        self.known = Some(Known::First(known));
        self.show()?;
        // What has no value at the moment may have one again. But a relay that
        // is a lamp now, or half of a blind, is not a switch any more.
        self.shown.forget(&mac, |domain, unique_id| {
            [thing::SWITCH, thing::LIGHT, thing::COVER, thing::EVENT].contains(&domain)
                || unique_id.ends_with("-input")
        })?;
        self.is_here();
        self.ask_by_message(address).await;
        Ok(())
    }

    async fn get(&self, address: &Address, path: &str) -> Result<Value, NoAnswer> {
        ask(address, path, self.password.as_ref(), self.pace().answer).await
    }

    /// Ask it to say how it is in a message of its own, which has more in it.
    async fn ask_by_message(&self, address: &Address) {
        if let Some(ear) = &self.shared.ear {
            ear.ask(address, self.coiot_port).await;
        }
    }

    /// The settings have changed.
    async fn read_again(&mut self, address: &Address, plan: &mut Plan) -> Result<(), End> {
        let Some(Known::First(known)) = &self.known else {
            return Ok(());
        };
        let info = known.info.clone();
        match self.read_first(address, info).await {
            // One that sleeps may have gone to sleep in between.
            Err(End::Trouble(Trouble::Silent)) if self.sleeps().is_some() => {}
            other => other?,
        }
        plan.revision = self.revision();
        Ok(())
    }

    /// Whether the device tells of changes by itself.
    fn tells(&self, plan: &Plan) -> bool {
        let Some(Known::First(known)) = &self.known else {
            return false;
        };
        let patience = known.tells().mul_f64(super::PERIODS);
        plan.told.is_some_and(|told| told.elapsed() < patience)
    }

    /// Plan the next look. A device that sleeps is not asked.
    fn look_later(&self, plan: &mut Plan) {
        let pace = self.pace();
        let wait = if self.tells(plan) {
            pace.look
        } else {
            pace.ask
        };
        plan.look_at = self.sleeps().is_none().then(|| Instant::now() + wait);
    }

    /// Ask the device how it is.
    async fn look_first(&mut self, address: &Address, plan: &mut Plan) -> Result<(), End> {
        if plan.in_doubt {
            // It was away for a moment. Another device may be there now, which
            // is not to be told a password.
            let hello = ask(address, "/shelly", None, self.pace().answer).await?;
            self.is_still(&hello["mac"])?;
        }
        if !self.tells(plan) {
            self.ask_by_message(address).await;
        }
        let said = {
            let before = plan.told;
            let said = self.get_and_hear(address, "/status", plan).await?;
            // What it has told meanwhile is newer than the answer may be.
            let is_newest = plan.told == before;
            said.map(|said| (said, is_newest))
        };
        match said {
            Ok((status, is_newest)) => {
                plan.in_doubt = false;
                self.is_still(&status["mac"])?;
                self.takes(plan, |known| {
                    if is_newest {
                        known.learn(status);
                    } else {
                        known.status = status;
                    }
                })?;
                self.look_later(plan);
                Ok(())
            }
            Err(NoAnswer::Silence) if !plan.in_doubt => {
                // Once is nothing yet.
                plan.in_doubt = true;
                plan.look_at = Some(Instant::now() + self.pace().first_pause);
                Ok(())
            }
            Err(why) => Err(why.into()),
        }
    }

    /// Whether `mac`, if it is one, is that of the device.
    fn is_still(&self, mac: &Value) -> Result<(), End> {
        let known = self.known.as_ref().map(Known::mac);
        match mac.as_str().and_then(thing::mac) {
            Some(mac) if known != Some(&mac) => Err(End::Again),
            _ => Ok(()),
        }
    }

    /// The same as [`get`](Self::get), and take what the device tells
    /// meanwhile.
    async fn get_and_hear(
        &mut self,
        address: &Address,
        path: &str,
        plan: &mut Plan,
    ) -> Result<Result<Value, NoAnswer>, End> {
        let (password, within) = (self.password.clone(), self.pace().answer);
        let mut asking = std::pin::pin!(ask(address, path, password.as_ref(), within));
        loop {
            tokio::select! {
                biased;
                Some(news) = self.seat.news.recv() => {
                    if let News::Told(said) = news {
                        self.hears_first(&said, plan)?;
                    }
                }
                answer = &mut asking => return Ok(answer),
            }
        }
    }

    /// The device has told how it is.
    fn hears_first(&mut self, said: &coap::Said, plan: &mut Plan) -> Result<(), End> {
        if said.is_by_itself {
            plan.told = Some(Instant::now());
        }
        self.has_told(said)?;
        self.plan_reading(plan);
        Ok(())
    }

    /// The device has told how it is, also when nobody is talking to it.
    pub(super) fn has_told(&mut self, said: &coap::Said) -> Result<(), Refused> {
        self.change(|known| {
            known.is_now(&said.text);
        })?;
        self.has_spoken();
        Ok(())
    }

    /// Change what is known, and plan what follows from it.
    fn takes(
        &mut self,
        plan: &mut Plan,
        change: impl FnOnce(&mut known::Known),
    ) -> Result<(), End> {
        self.change(change)?;
        self.plan_reading(plan);
        Ok(())
    }

    /// Read the settings soon if they have changed.
    fn plan_reading(&self, plan: &mut Plan) {
        let revision = self.revision();
        if revision == plan.revision {
            return;
        }
        // The first number it says is only that.
        if plan.revision.is_some() {
            plan.read_at = Some(Instant::now() + self.pace().settle);
        }
        plan.revision = revision;
    }

    /// Change what is known, and have the home show it.
    fn change(&mut self, change: impl FnOnce(&mut known::Known)) -> Result<(), Refused> {
        let Some(Known::First(known)) = &mut self.known else {
            return Ok(());
        };
        let before = known.clone();
        change(known);
        let presses = things::presses(Some(&before), known);
        let presses: Vec<Press> = presses
            .into_iter()
            .map(|(id, channel, kind)| Press {
                unique_id: format!("{}-{id}", known.info.mac),
                kind,
                channel: u64::try_from(channel).unwrap_or_default(),
                device: known.hostname(),
                generation: 1,
            })
            .collect();
        self.show()?;
        presses.iter().try_for_each(|press| self.shown.press(press))
    }

    /// Have the device do what somebody waits for. What it answers is how it is
    /// then.
    async fn do_first(
        &mut self,
        address: &Address,
        waiting: Waiting,
        plan: &mut Plan,
    ) -> Result<(), End> {
        let params: Vec<String> = waiting
            .order
            .params
            .iter()
            .filter_map(|(name, value)| Some(format!("{name}={}", escaped(&plain(value)?))))
            .collect();
        let path = format!("/{}?{}", waiting.order.to, params.join("&"));
        let answer = match self.get_and_hear(address, &path, plan).await {
            Ok(answer) => answer,
            Err(end) => {
                waiting.hears(Err(NotDone::NoAnswer));
                return Err(end);
            }
        };
        match answer {
            Ok(said) => {
                let part = waiting.order.part.clone();
                let shown = self.takes(plan, |known| known.is_answered(&part, &said));
                waiting.hears(Ok(()));
                shown
            }
            Err(NoAnswer::Silence) => {
                waiting.hears(Err(NotDone::NoAnswer));
                // Whether it is still there has to be asked.
                if self.sleeps().is_none() {
                    plan.in_doubt = true;
                    plan.look_at = Some(Instant::now());
                }
                Ok(())
            }
            Err(NoAnswer::Password) => {
                waiting.hears(Err(NotDone::Password));
                Err(End::Trouble(Trouble::WrongPassword))
            }
            Err(NoAnswer::Strange | NoAnswer::Refused) => {
                waiting.hears(Err(NotDone::NotTaken));
                Ok(())
            }
        }
    }
}
