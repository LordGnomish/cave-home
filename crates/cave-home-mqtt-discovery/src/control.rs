// SPDX-License-Identifier: Apache-2.0
//! The way from the home to an announced thing.
//!
//! What somebody wants goes to the task of the adapter, which knows what the
//! device understands now, and the answer comes back. Nothing is left behind
//! when the adapter ends: there is nobody then who takes an order.

use crate::entity::Message;
use crate::kinds::Thing;
use crate::routes::Number;
use crate::wish::{AskError, Color, Flash, LightWish, SERVICES, Wish};
use cave_home_automation::service::service_handler;
use cave_home_automation::state::valid_entity_id;
use cave_home_automation::{HassError, SupportsResponse};
use cave_home_hub::command::{self, Cover};
use cave_home_hub::{BoxFuture, Command, Control, ControlError, Home};
use serde_json::Value;
use std::num::NonZeroU8;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};

/// What a thing is told, and how it is then.
pub struct Asked {
    pub number: Number,
    pub entity_id: String,
    pub messages: Vec<Message>,
    pub then: Thing,
}

/// Those somebody wants something of.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Whom {
    Thing(Number),
    Entity(String),
    /// The entities a call of a service names.
    Named {
        domain: &'static str,
        service: &'static str,
        entity_ids: Vec<String>,
    },
    All {
        domain: &'static str,
    },
}

/// Something somebody wants.
pub struct Order {
    pub whom: Whom,
    pub wish: Wish,
    /// Whoever wants it waits here.
    answer: oneshot::Sender<Result<(), AskError>>,
}

impl Order {
    /// Whether nobody waits for the answer any more. A blind that moves after
    /// somebody has given up would do so for no reason that can be seen.
    pub fn is_given_up(&self) -> bool {
        self.answer.is_closed()
    }

    pub fn answer(self, answer: Result<(), AskError>) {
        // Nobody may be waiting any more.
        let _ = self.answer.send(answer);
    }
}

/// Send an order, and wait for the answer.
pub async fn ask(orders: &mpsc::Sender<Order>, whom: Whom, wish: Wish) -> Result<(), AskError> {
    let ended = || AskError::Unreachable("your home does not listen to it".to_owned());
    let (answer, answered) = oneshot::channel();
    let order = Order { whom, wish, answer };
    orders.send(order).await.map_err(|_| ended())?;
    answered.await.unwrap_or_else(|_| Err(ended()))
}

/// The [`Control`] of a light, a switch or a cover.
pub struct Outlet {
    pub number: Number,
    pub orders: mpsc::Sender<Order>,
}

impl Control for Outlet {
    fn command(&self, command: Command) -> BoxFuture<'_, Result<(), ControlError>> {
        let wish = wanted(command);
        Box::pin(async move {
            ask(&self.orders, Whom::Thing(self.number), wish?)
                .await
                .map_err(|error| match error {
                    AskError::Unreachable(why) => ControlError::Unreachable(why),
                    _ => ControlError::NotSupported,
                })
        })
    }
}

/// What the home wants, in the words of this crate.
fn wanted(command: Command) -> Result<Wish, ControlError> {
    let seconds = |time: Option<Duration>| time.map(|time| time.as_secs_f64());
    let flash = |flash: Option<command::Flash>| {
        flash.map(|flash| match flash {
            command::Flash::Short => Flash::Short,
            command::Flash::Long => Flash::Long,
        })
    };
    Ok(match command {
        Command::TurnOn(on) => {
            let mut light = LightWish {
                brightness: on.brightness.map(NonZeroU8::get),
                effect: on.effect,
                transition: seconds(on.transition),
                flash: flash(on.flash),
                ..LightWish::default()
            };
            light.color = match on.color {
                Some(command::Color::Kelvin(kelvin)) => {
                    light.kelvin = Some(kelvin);
                    None
                }
                // How bright it is belongs to the white one.
                Some(command::Color::White) => {
                    light.white = Some(light.brightness.take().unwrap_or(u8::MAX));
                    None
                }
                Some(command::Color::Hs(h, s)) => Some(Color::Hs([h, s])),
                Some(command::Color::Xy(x, y)) => Some(Color::Xy([x, y])),
                Some(command::Color::Rgb(red, green, blue)) => Some(Color::Rgb([red, green, blue])),
                Some(command::Color::Rgbw(red, green, blue, white)) => {
                    Some(Color::Rgbw([red, green, blue, white]))
                }
                Some(command::Color::Rgbww(red, green, blue, cold, warm)) => {
                    Some(Color::Rgbww([red, green, blue, cold, warm]))
                }
                None => None,
            };
            Wish::TurnOn(light)
        }
        Command::TurnOff(off) => Wish::TurnOff {
            transition: seconds(off.transition),
            flash: flash(off.flash),
        },
        Command::Cover(cover) => match cover {
            Cover::Open => Wish::Open,
            Cover::Close => Wish::Close,
            Cover::Stop => Wish::Stop,
            Cover::Position(position) => Wish::Position(position.get()),
            Cover::OpenTilt => Wish::OpenTilt,
            Cover::CloseTilt => Wish::CloseTilt,
            Cover::StopTilt => Wish::StopTilt,
            Cover::TiltPosition(position) => Wish::TiltPosition(position.get()),
        },
        _ => return Err(ControlError::NotSupported),
    })
}

/// The services this adapter has added to a home. The home itself has those of
/// lights, switches and covers.
#[derive(Debug, Default)]
pub struct Services(Vec<(&'static str, &'static str)>);

impl Services {
    /// Add every service of [`SERVICES`] that `home` does not have.
    pub fn add_to(home: &Home, orders: &mpsc::Sender<Order>) -> Self {
        let mut added = Vec::new();
        for (domain, services) in SERVICES {
            for service in services.iter().copied() {
                if home.services().has_service(domain, service) {
                    continue;
                }
                let orders = orders.clone();
                let handler = service_handler(move |call| {
                    let orders = orders.clone();
                    async move {
                        let (whom, wish) = read(domain, service, &call.data)?;
                        ask(&orders, whom, wish).await.map_err(HassError::msg)?;
                        Ok(None)
                    }
                });
                let schema =
                    Arc::new(move |data: &Value| read(domain, service, data).map(|_| data.clone()));
                let response = SupportsResponse::None;
                home.services()
                    .register(domain, service, handler, Some(schema), response);
                added.push((domain, service));
            }
        }
        Self(added)
    }

    /// Take them out of `home` again.
    pub fn remove_from(self, home: &Home) {
        for (domain, service) in self.0 {
            home.services().remove(domain, service);
        }
    }
}

/// What a call of `domain.service` with `data` wants, and of whom.
fn read(
    domain: &'static str,
    service: &'static str,
    data: &Value,
) -> Result<(Whom, Wish), HassError> {
    let invalid =
        |why: String| HassError::ServiceValidationError(format!("{domain}.{service} {why}"));
    let wish = Wish::from_service(domain, service, data).map_err(invalid)?;
    let given = data.get("entity_id");
    let given = given.ok_or_else(|| invalid("needs an `entity_id`".to_owned()))?;
    let named: Vec<String> = match given {
        Value::String(text) => text.split(',').map(|id| id.trim().to_lowercase()).collect(),
        Value::Array(list) => list
            .iter()
            .map(|id| id.as_str().unwrap_or_default().to_lowercase())
            .collect(),
        _ => vec![String::new()],
    };
    let whom = match &named[..] {
        [all] if all == "all" => Whom::All { domain },
        [none] if none == "none" => Whom::Named {
            domain,
            service,
            entity_ids: Vec::new(),
        },
        _ => {
            if !named.iter().all(|id| valid_entity_id(id)) {
                return Err(invalid("needs an `entity_id` that is one".to_owned()));
            }
            let mut entity_ids = Vec::new();
            for id in named {
                if !entity_ids.contains(&id) {
                    entity_ids.push(id);
                }
            }
            Whom::Named {
                domain,
                service,
                entity_ids,
            }
        }
    };
    Ok((whom, wish))
}
