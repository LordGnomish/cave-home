// SPDX-License-Identifier: Apache-2.0
//! The page about the energy of the home.

use super::{Reader, Site};
use crate::answer::{self, Answer};
use crate::energy::EnergySource;
use cave_home_portal::page::{Problem, Time};
use cave_home_portal::serving;
use hyper::StatusCode;

impl Site {
    /// Who knows about the energy of the home, if it counts it.
    pub(super) fn energy_source(&self) -> Option<&dyn EnergySource> {
        let source = self.energy.as_deref()?;
        source.is_there().then_some(source)
    }

    /// The page about the energy in the time `time`.
    pub(super) async fn energy(&self, reader: &Reader, time: Time) -> Answer {
        let Some(signed_in) = self.find(reader.cookies.clone()) else {
            return answer::see_other(serving::SIGN_IN);
        };
        let Some(source) = self.energy_source() else {
            return reader.problem(Problem::NoPage);
        };
        let Some(energies) = source.energies(time).await else {
            return reader.problem(Problem::Hub);
        };
        let html = reader.pages("").energy(time, &energies);
        self.kept(answer::page(StatusCode::OK, html), &signed_in)
    }
}
