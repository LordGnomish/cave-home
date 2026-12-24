// SPDX-License-Identifier: Apache-2.0
//! From the start to the stop: the lists in the home, and who changes them.

use super::item::{List, MOST, Missing};
use super::service::{
    FEATURES, add_item, get_items, remove_completed_items, remove_item, update_item,
};
use super::shelf::Shelf;
use super::{ListConfig, ListsConfig, ListsError, PLATFORM};
use cave_home_hub::service::ServiceHandle;
use cave_home_hub::{Attributes, Clock, ControlError, Home, NewEntity, OwnEntity};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::fmt;
use std::future::Future;
use std::sync::{Arc, Weak};
use tokio::task::spawn_blocking;

/// The lists of a home. They stop with [`stop`](Self::stop).
pub struct Lists(Arc<Inner>);

struct Inner {
    home: Home,
    known: Vec<Known>,
    services: Mutex<Vec<ServiceHandle>>,
    shelf: Shelf,
}

/// One list in the home.
struct Known {
    id: String,
    entity: OwnEntity,
    /// `None` if nobody can read it, and after the stop. Held while the file is
    /// written.
    list: Mutex<Option<List>>,
}

impl Known {
    /// Show how many entries are left as the list is now. Two changes can be shown
    /// in the other order, and both show the same then.
    fn show(&self) -> Result<(), ListsError> {
        let left = self.list.lock().as_ref().map(List::left);
        let Some(left) = left else {
            return Ok(self.entity.set_available(false)?);
        };
        let features = ("supported_features".to_owned(), json!(FEATURES));
        self.entity
            .report(&left.to_string(), Attributes::from([features]))?;
        Ok(())
    }
}

impl fmt::Debug for Lists {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Lists").finish_non_exhaustive()
    }
}

impl Lists {
    /// Bring the lists in `config` into `home`. Those that an earlier start has
    /// added and `config` does not have any more leave the home, and their files
    /// stay.
    ///
    /// # Errors
    /// Something in `config` makes no sense, or the home has stopped. Nothing was
    /// added then.
    pub async fn start(config: ListsConfig, home: Home) -> Result<Self, ListsError> {
        config.check()?;
        let shelf = shelf(&home);
        let place = shelf.clone();
        let read = spawn_blocking(move || {
            let lists = config.lists.into_iter();
            lists
                .map(|one| (place.read(&one.id), one))
                .collect::<Vec<_>>()
        });
        let read = read.await.map_err(|_| ListsError::Stopped)?;
        let bus = home.bus().clone();
        let mut given = Some((read, home));
        let mut started = Err(ListsError::Stopped);
        bus.in_turn(&mut || {
            if let Some((read, home)) = given.take() {
                started = Inner::begin(read, home, shelf.clone());
            }
        });
        started.map(Self)
    }

    /// Take the lists out of `home` that an earlier start has left there. This is
    /// for a home that has none any more, while none are started. Their files
    /// stay.
    ///
    /// # Errors
    /// The home has stopped.
    pub fn forget(home: &Home) -> Result<(), ListsError> {
        for entity in home.own_entities(PLATFORM) {
            entity.remove()?;
        }
        Ok(())
    }

    /// Stop, and wait until everything is written. Nothing changes the files from
    /// then on, and the lists are not available. A second stop does nothing.
    pub async fn stop(&self) {
        let services = std::mem::take(&mut *self.0.services.lock());
        if services.is_empty() {
            return;
        }
        drop(services);
        let inner = self.0.clone();
        let _ = spawn_blocking(move || {
            for known in &inner.known {
                // It waits for whoever is writing.
                *known.list.lock() = None;
                // In a home that has stopped there is nothing to be done.
                let _ = known.entity.set_available(false);
            }
        })
        .await;
    }
}

fn shelf(home: &Home) -> Shelf {
    let folder = home.file_path().parent();
    Shelf::below(folder.unwrap_or_else(|| home.file_path()))
}

fn add(home: &Home, config: &ListConfig) -> Result<OwnEntity, ListsError> {
    let entity = |name: &str| NewEntity {
        platform: PLATFORM.to_owned(),
        unique_id: config.id.clone(),
        domain: PLATFORM.to_owned(),
        name: name.to_owned(),
        device: None,
    };
    let own = home.own_entities(PLATFORM);
    // The id in the home comes from the first name it has.
    if !own.iter().any(|entity| entity.unique_id() == config.id) {
        home.add(entity(&config.id), None)?;
    }
    Ok(home.add(entity(config.name.trim()), None)?)
}

impl Inner {
    fn begin(
        read: Vec<(Result<List, String>, ListConfig)>,
        home: Home,
        shelf: Shelf,
    ) -> Result<Arc<Self>, ListsError> {
        for entity in home.own_entities(PLATFORM) {
            if !read.iter().any(|(_, one)| one.id == entity.unique_id()) {
                entity.remove()?;
            }
        }
        let mut known = Vec::new();
        for (list, config) in read {
            let entity = add(&home, &config)?;
            if let Err(why) = &list {
                let (name, file) = (config.name.trim(), shelf.file(&config.id));
                let file = file.display();
                tracing::warn!(
                    "your home cannot read the list `{name}` and leaves its file {file} as it is: \
                     {why} — put the file right, or move it away for an empty list, and start \
                     your home again"
                );
            }
            known.push(Known {
                id: config.id,
                entity,
                list: Mutex::new(list.ok()),
            });
        }
        let inner = Arc::new(Self {
            home,
            known,
            services: Mutex::default(),
            shelf,
        });
        for known in &inner.known {
            known.show()?;
        }
        let services = Self::offer(&inner)?;
        *inner.services.lock() = services;
        Ok(inner)
    }

    fn offer(inner: &Arc<Self>) -> Result<Vec<ServiceHandle>, ListsError> {
        let home = &inner.home;
        let lists = || Arc::downgrade(inner);
        let (adds, updates, removes, clears, gets) = (lists(), lists(), lists(), lists(), lists());
        Ok(vec![
            home.add_service(add_item(), move |asked, new| {
                change(&adds, asked.entity.unique_id, move |list, clock| {
                    if list.is_full() {
                        let why = format!("there are {MOST} entries in the list, and no more fit");
                        return Err(ControlError::Unsuitable(why));
                    }
                    list.add(new.item.clone(), new.due(clock), new.description());
                    Ok(true)
                })
            })?,
            home.add_service(update_item(), move |asked, update| {
                change(&updates, asked.entity.unique_id, move |list, clock| {
                    let now = clock.now();
                    list.update(&update.item, update.change(clock), now)
                        .map_err(missing)?;
                    Ok(true)
                })
            })?,
            home.add_service(remove_item(), move |asked, names| {
                change(&removes, asked.entity.unique_id, move |list, _| {
                    list.remove(&names).map_err(missing)?;
                    Ok(!names.is_empty())
                })
            })?,
            home.add_service(remove_completed_items(), move |asked, ()| {
                change(&clears, asked.entity.unique_id, |list, _| {
                    Ok(list.remove_completed())
                })
            })?,
            home.add_service(get_items(), move |asked, of| {
                let lists = gets.upgrade();
                async move {
                    let lists = lists.ok_or_else(gone)?;
                    let known = lists.known(&asked.entity.unique_id)?;
                    let said = known.list.lock().as_ref().map(|list| list.said(&of));
                    let said = said.ok_or_else(gone)?;
                    Ok(Some(json!({ "items": said })))
                }
            })?,
        ])
    }

    fn known(&self, id: &str) -> Result<&Known, ControlError> {
        let mut known = self.known.iter();
        known.find(|known| known.id == id).ok_or_else(gone)
    }

    /// Have `change` change the list `id`. It counts once the disk has it.
    fn change(
        &self,
        id: &str,
        change: impl FnOnce(&mut List, &Clock) -> Result<bool, ControlError>,
    ) -> Result<(), ControlError> {
        let known = self.known(id)?;
        let mut list = known.list.lock();
        let mut changed = list.clone().ok_or_else(gone)?;
        if !change(&mut changed, self.home.clock())? {
            return Ok(());
        }
        self.shelf.write(id, &changed).map_err(|error| {
            let why = format!("the disk of your home does not take it ({error})");
            ControlError::Unsuitable(why)
        })?;
        *list = Some(changed);
        // Whoever hears of the change may ask for the list.
        drop(list);
        // A home that has stopped shows nothing any more.
        self.home.bus().in_turn(&mut || drop(known.show()));
        Ok(())
    }
}

/// [`Inner::change`] where it may wait for the disk.
fn change<C>(
    lists: &Weak<Inner>,
    id: String,
    change: C,
) -> impl Future<Output = Result<Option<Value>, ControlError>> + Send + use<C>
where
    C: FnOnce(&mut List, &Clock) -> Result<bool, ControlError> + Send + 'static,
{
    let lists = lists.upgrade();
    async move {
        let lists = lists.ok_or_else(gone)?;
        let changed = spawn_blocking(move || lists.change(&id, change)).await;
        changed.map_err(|_| gone())?.map(|()| None)
    }
}

fn gone() -> ControlError {
    ControlError::Unsuitable("your home does not have this list at the moment".to_owned())
}

fn missing(Missing(name): Missing) -> ControlError {
    ControlError::Unsuitable(format!("there is no `{name}` in the list"))
}
