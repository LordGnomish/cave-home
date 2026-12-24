// SPDX-License-Identifier: Apache-2.0
//! The service for more heat: `heat_pump.extra_heat`, for the switch of the
//! same name.

use super::entities::{PLATFORM, Thing};
use super::extra::{A_DAY, WARMER_ROOMS, seconds};
use super::orders::{MoreHeat, Order, Way, Wish};
use super::pump::device_with_more_heat;
use cave_home_hub::service::{EntityService, Field, Fields, ServiceHandle, Whom};
use cave_home_hub::{ControlError, Home, Refused};
use std::collections::BTreeSet;
use std::time::Duration;
use tokio::sync::mpsc;

/// Which devices take their orders where, `None` for all others.
type Ways = Vec<(Option<BTreeSet<String>>, mpsc::Sender<Order>)>;

/// The services of the adapter, for as long as this lives.
pub struct Services {
    _extra_heat: ServiceHandle,
}

impl Services {
    pub fn offer(home: &Home, ways: Ways) -> Result<Self, Refused> {
        let switches = Whom::Platform {
            platform: PLATFORM,
            domain: "switch",
        };
        let extra_heat = EntityService::new(PLATFORM, "extra_heat", switches, more_heat).takes(&[
            "duration",
            "hot_water",
            "rooms_by",
        ]);
        let handle = home.add_service(extra_heat, move |asked, wish| {
            let device = device_with_more_heat(&asked.entity.platform, &asked.entity.unique_id);
            let way = device.and_then(|device| {
                let mut ways = ways.iter();
                let is_its = |ids: &Option<BTreeSet<String>>| {
                    ids.as_ref().is_none_or(|ids| ids.contains(&device))
                };
                let (_, orders) = ways.find(|(ids, _)| is_its(ids))?;
                Some(Way {
                    device: device.clone(),
                    thing: Thing::ExtraHeat,
                    orders: orders.clone(),
                })
            });
            async move {
                let way = way.ok_or(ControlError::NotSupported)?;
                way.ask(Wish::MoreHeat(wish)).await?;
                Ok(None)
            }
        })?;
        Ok(Self {
            _extra_heat: handle,
        })
    }
}

fn at_most_a_day(field: Field<'_>) -> Result<Duration, String> {
    let lasts = field.duration()?;
    if seconds(lasts) > A_DAY {
        return Err(field.takes("a day at most"));
    }
    Ok(lasts)
}

fn more_heat(fields: Fields<'_>) -> Result<MoreHeat, String> {
    let degrees = |name, range| {
        let field = fields.get(name);
        field.map(|field| field.number_in(range)).transpose()
    };
    Ok(MoreHeat {
        lasts: fields.get("duration").map(at_most_a_day).transpose()?,
        // `VICARE_TEMP_WATER_MIN` and `VICARE_TEMP_WATER_MAX` of Home Assistant.
        hot_water: degrees("hot_water", 10.0..=60.0)?,
        rooms_by: degrees("rooms_by", WARMER_ROOMS)?,
    })
}
