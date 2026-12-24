// SPDX-License-Identifier: Apache-2.0
//! What a lock of Nuki can do and other locks cannot, as services of the home:
//! `nuki.lock_n_go` and `nuki.set_continuous_mode`, as in Home Assistant
//! (`components/nuki/services.yaml`), with the code of the household next to it.

use super::board::Board;
use super::orders::Wish;
use super::things::PLATFORM;
use cave_home_hub::service::{Asked, EntityService, Field, Fields, ServiceHandle, Whom};
use cave_home_hub::{ControlError, Home, Refused};
use parking_lot::Mutex;
use std::sync::Arc;

const LOCKS: Whom = Whom::Platform {
    platform: PLATFORM,
    domain: "lock",
};

/// What a call wants, and the code that somebody has typed for it.
type Wanted = (Wish, Option<String>);

/// Offer both services in `home` for the locks on `board`.
pub fn offer(home: &Home, board: &Arc<Mutex<Board>>) -> Result<[ServiceHandle; 2], Refused> {
    let lock_n_go = EntityService::new(PLATFORM, "lock_n_go", LOCKS, |fields| {
        let unlatch = fields.get("unlatch").map(Field::yes_or_no).transpose()?;
        let unlatch = unlatch.unwrap_or_default();
        Ok((Wish::LockNGo { unlatch }, code(fields)?))
    });
    let continuous = EntityService::new(PLATFORM, "set_continuous_mode", LOCKS, |fields| {
        let is_on = fields.need("enable")?.yes_or_no()?;
        Ok((Wish::Continuous(is_on), code(fields)?))
    });
    let ask = |board: &Arc<Mutex<Board>>| {
        let board = board.clone();
        move |asked: Asked, wanted: Wanted| {
            let way = board.lock().way(&asked.entity.unique_id);
            async move {
                let (wish, code) = wanted;
                way?.ask(wish, code.as_deref()).await?;
                Ok::<_, ControlError>(None)
            }
        }
    };
    Ok([
        home.add_service(lock_n_go.takes(&["unlatch", "code"]), ask(board))?,
        home.add_service(continuous.takes(&["enable", "code"]), ask(board))?,
    ])
}

fn code(fields: Fields<'_>) -> Result<Option<String>, String> {
    fields.get("code").map(Field::text).transpose()
}
