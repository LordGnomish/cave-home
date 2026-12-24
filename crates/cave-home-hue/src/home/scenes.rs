// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
// Copyright 2026 cave-home contributors
// Source: home-assistant/core homeassistant/components/hue/scene.py
// Source: home-assistant/core homeassistant/components/hue/services.yaml (activate_scene)
//! Choosing a scene of the Hue app: `scene.turn_on` of the home, and
//! `hue.activate_scene` with everything Hue has for it.

use super::light::{LONGEST_TRANSITION, Now, milliseconds};
use super::link::Link;
use super::view::PLATFORM;
use cave_home_hub::service::{EntityService, Field, Fields, ServiceHandle, Whom};
use cave_home_hub::{BoxFuture, Command, Control, ControlError, Home, Refused};
use parking_lot::Mutex;
use serde_json::json;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

/// The way to each scene, by the id of its resource.
pub type Scenes = Arc<Mutex<HashMap<String, SceneWay>>>;

/// The way to a scene.
#[derive(Clone)]
pub struct SceneWay {
    pub link: Arc<Link>,
    /// The id of its resource.
    pub id: String,
    /// Whether it changes with the time of the day by itself.
    pub is_smart: bool,
    pub now: Arc<Mutex<Now>>,
}

/// How far the clocks of the home and of the bridge can be apart, together with
/// the time a command takes.
const APART: Duration = Duration::from_secs(10);

/// When a scene was chosen last.
///
/// The home knows it when it has asked the bridge, and the bridge says so by its
/// own clock, before its answer or some time later. That is one choice, and a
/// rule for it runs once.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Choice {
    time: Option<OffsetDateTime>,
    /// Whether it was the home that chose it.
    is_of_home: bool,
    /// When the bridge has said so.
    heard_at: Option<Instant>,
}

impl Choice {
    /// The bridge says that it was chosen at `time`.
    pub fn by_the_bridge(&mut self, time: &str) {
        let Ok(time) = OffsetDateTime::parse(time, &Rfc3339) else {
            return;
        };
        let is_known = self.time.is_some_and(|known| {
            let apart = if self.is_of_home {
                APART
            } else {
                Duration::ZERO
            };
            time <= known + apart
        });
        if !is_known {
            *self = Self {
                time: Some(time),
                is_of_home: false,
                heard_at: Some(Instant::now()),
            };
        }
    }

    /// The home has chosen it just now, by a command it began at `began`.
    fn by_the_home(&mut self, began: Instant) {
        // The bridge was quicker to say so.
        let is_heard = !self.is_of_home && self.heard_at.is_some_and(|heard_at| heard_at >= began);
        if !is_heard {
            self.time = Some(OffsetDateTime::now_utc());
        }
        self.is_of_home = true;
    }

    /// As the state of the scene.
    pub fn state(&self) -> String {
        let state = self.time.map(super::shown::written);
        state.unwrap_or_else(|| "unknown".to_owned())
    }
}

/// How a scene is to be shown. What is `None` is as the scene has it.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Wanted {
    transition: Option<Duration>,
    /// Whether the lamps go on changing among the colours of the scene.
    is_dynamic: bool,
    /// How fast they do, from 0 to 1. It stays with the scene.
    speed: Option<f64>,
    /// In percent.
    brightness: Option<f64>,
}

impl SceneWay {
    async fn choose(&self, wanted: Wanted) -> Result<(), ControlError> {
        let began = Instant::now();
        if self.is_smart {
            let body = json!({"recall": {"action": "activate"}});
            self.link.send("smart_scene", &self.id, body).await?;
        } else {
            if let Some(speed) = wanted.speed {
                let body = json!({ "speed": speed });
                self.link.send("scene", &self.id, body).await?;
            }
            let action = if wanted.is_dynamic {
                "dynamic_palette"
            } else {
                "active"
            };
            let mut recall = json!({ "action": action });
            if let Some(transition) = wanted.transition {
                let duration = milliseconds(transition).min(LONGEST_TRANSITION);
                recall["duration"] = json!(duration);
            }
            if let Some(brightness) = wanted.brightness {
                recall["dimming"] = json!({ "brightness": brightness });
            }
            let body = json!({ "recall": recall });
            self.link.send("scene", &self.id, body).await?;
        }
        self.now.lock().choice.by_the_home(began);
        self.link.chosen.notify_one();
        Ok(())
    }
}

impl Control for SceneWay {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let Command::Activate(transition) = command else {
                return Err(ControlError::NotSupported);
            };
            let wanted = Wanted {
                transition,
                ..Wanted::default()
            };
            self.choose(wanted).await
        })
    }
}

/// The scenes of a room to choose from by their names.
pub struct ToChoose {
    pub scenes: Scenes,
    /// Each name with the id of its scene.
    pub choices: Vec<(String, String)>,
}

impl Control for ToChoose {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        Box::pin(async move {
            let Command::Select(option) = command else {
                return Err(ControlError::NotSupported);
            };
            let mut choices = self.choices.iter();
            let chosen = choices.find(|(name, _)| *name == option);
            let way = chosen.and_then(|(_, id)| self.scenes.lock().get(id).cloned());
            let way = way.ok_or(ControlError::NotSupported)?;
            way.choose(Wanted::default()).await
        })
    }
}

/// Have `home` offer `hue.activate_scene`, for as long as the handle is there.
///
/// # Errors
/// [`Refused::Stopped`]
pub fn offer(home: &Home, scenes: &Scenes) -> Result<ServiceHandle, Refused> {
    let whom = Whom::Platform {
        platform: PLATFORM,
        domain: "scene",
    };
    let service = EntityService::new(PLATFORM, "activate_scene", whom, read);
    let service = service.takes(&["transition", "dynamic", "speed", "brightness"]);
    let scenes = scenes.clone();
    home.add_service(service, move |asked, wanted| {
        let way = scenes.lock().get(&asked.entity.unique_id).cloned();
        async move {
            let way = way.ok_or(ControlError::NotSupported)?;
            way.choose(wanted).await.map(|()| None)
        }
    })
}

fn read(fields: Fields<'_>) -> Result<Wanted, String> {
    let number = |name, least, most| {
        let field = fields.get(name);
        field.map(|field| field.number_in(least..=most)).transpose()
    };
    let is_dynamic = fields.get("dynamic").map(Field::yes_or_no);
    Ok(Wanted {
        transition: number("transition", 0.0, 3600.0)?.map(Duration::from_secs_f64),
        is_dynamic: is_dynamic.transpose()?.unwrap_or(false),
        speed: number("speed", 0.0, 100.0)?.map(|percent| percent / 100.0),
        brightness: number("brightness", 1.0, 255.0)?.map(|level| level / 255.0 * 100.0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ahead(seconds: i64) -> String {
        let time = OffsetDateTime::now_utc() + time::Duration::seconds(seconds);
        super::super::shown::written(time)
    }

    #[test]
    fn a_choice_of_the_home_is_not_told_again_by_the_bridge() {
        let mut choice = Choice::default();
        assert_eq!(choice.state(), "unknown");
        choice.by_the_home(Instant::now());
        let state = choice.state();
        for time in [ahead(5), ahead(-5), "no time".to_owned()] {
            choice.by_the_bridge(&time);
            assert_eq!(choice.state(), state, "{time}");
        }
        let later = ahead(15);
        choice.by_the_bridge(&later);
        assert_eq!(choice.state(), later);
        // What it was before does not come back.
        choice.by_the_bridge(&ahead(12));
        assert_eq!(choice.state(), later);
    }

    #[test]
    fn the_bridge_can_say_so_before_it_answers() {
        let mut choice = Choice::default();
        let began = Instant::now();
        let time = ahead(1);
        choice.by_the_bridge(&time);
        choice.by_the_home(began);
        choice.by_the_bridge(&ahead(2));
        assert_eq!(choice.state(), time);
        // The next one of the home is another one.
        std::thread::sleep(Duration::from_millis(5));
        choice.by_the_home(Instant::now());
        assert_ne!(choice.state(), time);
    }
}
