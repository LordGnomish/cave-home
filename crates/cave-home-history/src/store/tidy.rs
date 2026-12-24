// SPDX-License-Identifier: Apache-2.0
//! Keeping order on the disk: from memory to segments, from many small files
//! to few, from details to averages, and what is too old goes.
//!
//! Every step leaves a store that can be opened. A new file is there under
//! its name before the ones it replaces are removed, and says which those
//! are.

use super::history::{DAMAGED, History, Unfinished, day_of, set_aside};
use super::hot::Hot;
use super::log::{Op, UNFINISHED, log_name};
use super::segment::{About, DAY, Entity, FIVE_MINUTES, HOUR, Kind, Listed, Segment};
use super::segment::{NotNow, SegmentWriter, Unreadable};
use super::value::Move;
use super::value::{Description, Entry, Value};
use super::window::{Meter, Rule, Standing, Sum, Window, windows_of};
use crate::retention::Disposition;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Error, ErrorKind, Result};
use std::ops::Range;
use std::sync::Arc;

/// How long after its end a day is taken to be over: something may come late.
const LATE: i64 = 600_000;
/// So many files of a day are put together to one.
const FILES: usize = 8;
/// So many days of old averages are in one file.
const GROUP: [(Kind, i64); 2] = [(Kind::FiveMinutes, 8), (Kind::Hours, 32)];
/// The bytes that a state in memory takes on the disk, at most in all but odd
/// homes.
const STATE: u64 = 32;

type Segments = Vec<Arc<Segment>>;

/// The file that says what was the state when a day began, if there is one.
struct Before(Option<Arc<Segment>>);

impl Before {
    fn opening(&self, id: &str) -> Option<Standing> {
        self.0.as_ref()?.entity(id)?.closing.clone()
    }

    /// Whether `day` begins with what was the state then, of all there was. It
    /// does not when something came late for the day before.
    fn goes_on_in(&self, day: &Segment) -> bool {
        let Some(before) = &self.0 else { return true };
        let mut entities = day.entities().iter();
        let mut earlier = before.entities().iter();
        entities.all(|listed| listed.opening == self.opening(&listed.id))
            && earlier.all(|it| is_gone(it.closing.as_ref()) || day.entity(&it.id).is_some())
    }
}

/// Whether nothing is left of an entity. A meter that comes back goes on from
/// its last number.
fn is_gone(standing: Option<&Standing>) -> bool {
    standing.is_none_or(|s| s.value == Value::Nothing && s.number.is_none())
}

/// What `id` in the file `number` is called after `moves`, `None` if it is
/// gone.
pub fn id_now(moves: &[Move], number: u64, id: &Arc<str>) -> Option<Arc<str>> {
    let mut later = moves.iter().filter(|it| it.before > number);
    later.try_fold(id.clone(), |id, it| it.now(&id))
}

/// Whether `it` is about something that is in `segment`.
fn is_about(it: &Move, segment: &Segment) -> bool {
    let mut entities = segment.entities().iter();
    it.before > segment.about.number && entities.any(|listed| it.concerns(&listed.id))
}

/// Whether `segment` has an entity that got another id, also if it got the
/// first one back: as long as it is not written anew it needs all of `moves`.
fn is_due(moves: &[Move], segment: &Segment) -> bool {
    moves.iter().any(|it| is_about(it, segment))
}

/// Those of `moves` that are not done yet: from the first one on that some of
/// `segments` waits for, or a file that could not be read may. None of them is
/// left out, for the later ones go on from the earlier ones.
fn needed(moves: &[Move], segments: &[Arc<Segment>], unread: &[u64]) -> Vec<Move> {
    let is_needed = |it: &Move| {
        unread.iter().any(|number| *number < it.before)
            || segments.iter().any(|segment| is_about(it, segment))
    };
    let first = moves.iter().position(is_needed);
    first.map_or_else(Vec::new, |first| moves[first..].to_vec())
}

/// Whether nothing waits for a file that was not read.
fn all_read(unfinished: &Unfinished) -> Result<()> {
    if unfinished.moves.is_empty() {
        return Ok(());
    }
    Err(Error::other("a part of it cannot be read at the moment"))
}

impl History {
    /// Put the files in order, for a home in which it is `now`: call it every
    /// few minutes. Most of the time there is nothing to do. It takes a few
    /// seconds once a day, during which the history can be read and written.
    ///
    /// Without `may_expire` nothing goes because of its age, for a home that
    /// is not sure what time it is.
    ///
    /// # Errors
    /// The disk did not take something. Everything is still there, and the
    /// next call tries again.
    pub fn tidy(&self, now: i64, may_expire: bool) -> Result<()> {
        let mut unfinished = self.unfinished.lock();
        let moved = self.finish_moves(&mut unfinished);
        let is_moved = moved.is_ok();
        let mut steps = vec![
            moved,
            self.remove_left(&mut unfinished),
            self.empty_memory(&mut unfinished, Some(now)),
        ];
        // Files with an earlier id in them are not put together with those of
        // now, in which the same id may be another entity.
        if is_moved {
            steps.extend([
                self.repair(&mut unfinished),
                self.put_together(&mut unfinished),
                self.close_days(&mut unfinished, now),
                self.group(&mut unfinished, now),
            ]);
        }
        // What only removes files is done in any case: it makes the room for
        // which the rest may be waiting.
        if may_expire {
            steps.push(self.expire(now));
        }
        steps.push(self.keep_limit());
        drop(unfinished);
        steps.into_iter().collect()
    }

    /// Try again to remove what could not be removed.
    fn remove_left(&self, unfinished: &mut Unfinished) -> Result<()> {
        if unfinished.left.is_empty() {
            return Ok(());
        }
        unfinished.left.retain(|_, name| {
            let removed = self.disk.remove(name);
            removed.is_err_and(|error| error.kind() != ErrorKind::NotFound)
        });
        self.disk.sync_folder()
    }

    /// Whether the disk has place for `bytes` more, of which `share` is the
    /// largest part that may be taken of what is free.
    fn room_for(&self, bytes: u64, share: u64) -> Result<()> {
        let free = self.disk.free()?.saturating_sub(self.settings.keep_free);
        if free / share < bytes {
            return Err(ErrorKind::StorageFull.into());
        }
        Ok(())
    }

    /// Write a file with `entities`, which come from `sources`. It is there only
    /// if all of those could be read, because they go then.
    fn write(
        &self,
        about: About,
        sources: &[Arc<Segment>],
        entities: impl Iterator<Item = Entity>,
    ) -> Result<Arc<Segment>> {
        for source in sources {
            source.begin_reading();
        }
        let unfinished = format!("{UNFINISHED}{}", about.number);
        let name = about.name();
        let write = || {
            let mut writer = SegmentWriter::create(&*self.disk, about)?;
            for entity in entities {
                writer.add(&entity)?;
            }
            for source in sources {
                source.all_read()?;
            }
            writer.finish()
        };
        write().map(Arc::new).map_err(|error| {
            // It takes room that is needed, under whichever name it has.
            let _ = self.disk.remove(&unfinished);
            let _ = self.disk.remove(&name);
            // It may say that others are not needed. So it is gone before
            // anything else is.
            let _ = self.disk.sync_folder();
            match error {
                Unreadable::Disk(error) => error,
                other => Error::other(other),
            }
        })
    }

    fn about(&self, kind: Kind, first_day: i64, days: i64) -> About {
        About {
            kind,
            number: self.next_number(),
            first_day,
            days,
            present: u64::from(days == 1),
            level: 0,
            is_sealed: false,
            source: 0,
            written_at: self.known_until(),
            replaces: Vec::new(),
        }
    }

    // ---- from memory to segments ------------------------------------------

    /// Write what is in memory to segments, one for each day, if there is
    /// enough of it or a day is over by `now`; without that in any case.
    fn empty_memory(&self, unfinished: &mut Unfinished, now: Option<i64>) -> Result<()> {
        let is_due = now.is_none_or(|now| self.is_memory_due(now));
        if self.view.read().frozen.is_none() && !is_due {
            return Ok(());
        }
        self.freeze(unfinished)?;
        // The moves that a log says have to be in a later one before it goes.
        self.log.lock().write_out(self.settings.keep_free)?;
        let frozen = self.view.read().frozen.clone();
        let Some(frozen) = frozen else { return Ok(()) };
        let mut new: Segments = Vec::new();
        let days = frozen.days();
        let mut write_all = || -> Result<()> {
            self.room_for(frozen.len as u64 * STATE, 1)?;
            for day in &days {
                let mut about = self.about(Kind::Detail, *day, 1);
                if Some(day) == days.last() {
                    // Only now is all of it in segments.
                    about.replaces.clone_from(&unfinished.logs);
                }
                new.push(self.write(about, &[], entities_of(&frozen, *day))?);
            }
            Ok(())
        };
        if let Err(error) = write_all() {
            // It is all written again the next time.
            for segment in new {
                let _ = self.disk.remove(&segment.about.name());
            }
            return Err(error);
        }
        let mut view = self.view.write();
        view.segments.extend(new);
        view.frozen = None;
        drop(view);
        let logs = std::mem::take(&mut unfinished.logs);
        self.log.lock().leave_out(&logs);
        for number in logs {
            // One after the other: no segment says that they are not needed
            // if there was nothing to write, and what a later one takes back
            // must not be there without it.
            let is_damaged = unfinished.damaged_logs.contains(&number);
            let log = vec![(number, log_name(number), is_damaged)];
            self.remove_files(log, &mut unfinished.left)?;
        }
        Ok(())
    }

    fn is_memory_due(&self, now: i64) -> bool {
        let logs: u64 = self.log.lock().files().iter().map(|(_, size)| size).sum();
        let view = self.view.read();
        if view.hot.len == 0 && logs == 0 {
            return false;
        }
        view.hot.len >= self.sizes.hot
            || logs >= 8 * self.sizes.log as u64
            || view
                .hot
                .days()
                .first()
                .is_some_and(|day| is_over(*day, now))
    }

    /// Have what is in memory stand still, and go on with an empty memory and
    /// a new log.
    fn freeze(&self, unfinished: &mut Unfinished) -> Result<()> {
        if self.view.read().frozen.is_some() {
            return Ok(());
        }
        let mut log = self.log.lock();
        log.write_out(self.settings.keep_free)?;
        unfinished.logs = log.next_file();
        let mut view = self.view.write();
        for it in needed(&unfinished.moves, &view.segments, &unfinished.unread) {
            log.tell(Op::Move(it));
        }
        view.frozen = Some(Arc::new(std::mem::take(&mut view.hot)));
        view.hot_log = log.number();
        drop(view);
        drop(log);
        Ok(())
    }

    // ---- another id, or none -----------------------------------------------

    /// Take out the history of the entity `id` and of its attributes. It is in
    /// no file afterwards; files that are damaged and were set aside go with
    /// it, because nobody knows what is in them. What is recorded later begins
    /// a new history.
    ///
    /// It writes every file anew that has something of the entity, which can
    /// take some seconds.
    ///
    /// # Errors
    /// The disk did not take something. It goes on with the next
    /// [`tidy`](Self::tidy). Or there is a file that the disk did not read
    /// when the history was opened: it goes on when that can be read, at one
    /// of the next openings.
    pub fn remove(&self, id: &str) -> Result<()> {
        self.move_entity(id, None)
    }

    /// Have the history of the entity `id` and of its attributes under the id
    /// `to`. If there is a history already, the two become one.
    ///
    /// # Errors
    /// As for [`remove`](Self::remove).
    pub fn rename(&self, id: &str, to: &str) -> Result<()> {
        if id == to || to.is_empty() {
            return Ok(());
        }
        self.move_entity(id, Some(to.into()))
    }

    /// The first half of [`remove`](Self::remove), which costs next to nothing:
    /// nobody finds anything about the entity `id` any more, and the next
    /// [`save`](Self::save) writes down that it is gone. The files go on having
    /// it until [`finish`](Self::finish) or the next [`tidy`](Self::tidy), which
    /// write them anew once for all that was taken out until then. If neither
    /// comes, the next opening does it.
    pub fn take_out(&self, id: &str) {
        self.note(&mut self.unfinished.lock(), id, None);
    }

    /// Bring everything that was [taken out](Self::take_out) to the files.
    ///
    /// # Errors
    /// The disk did not take something. It goes on with the next
    /// [`tidy`](Self::tidy).
    pub fn finish(&self) -> Result<()> {
        self.finish_moves(&mut self.unfinished.lock())
    }

    fn move_entity(&self, id: &str, to: Option<Arc<str>>) -> Result<()> {
        let mut unfinished = self.unfinished.lock();
        // Those that wait come first, also if they go on waiting.
        let waiting = self.finish_moves(&mut unfinished);
        let moved = if self.note(&mut unfinished, id, to) {
            self.finish_moves(&mut unfinished)
        } else {
            waiting
        };
        let moved = moved.and_then(|()| all_read(&unfinished));
        drop(unfinished);
        moved
    }

    /// Have the entity `id` go to `to`, or away, in all that is read from now
    /// on, and tell the log. Returns whether there is anything to do.
    fn note(&self, unfinished: &mut Unfinished, id: &str, to: Option<Arc<str>>) -> bool {
        let it = Move {
            from: id.into(),
            to,
            before: self.next_number(),
        };
        let mut log = self.log.lock();
        let mut view = self.view.write();
        let is_known = view.entities.keys().any(|id| it.concerns(id));
        // One that nobody knows may be in a file that nobody could read, unless
        // the last that was told about it is the same, and later than all those.
        let is_about_it = |old: &&Move| old.from == it.from || old.to.as_ref() == Some(&it.from);
        let last = unfinished.moves.iter().rev().find(is_about_it);
        let newest = unfinished.unread.iter().max();
        let is_told = last.is_some_and(|last| {
            let is_same = (&last.from, &last.to) == (&it.from, &it.to);
            is_same && newest.is_none_or(|newest| *newest < last.before)
        });
        let is_new = newest.is_some() && !is_told;
        if !is_known && !is_new {
            return false;
        }
        view.move_entity(&it);
        view.moves.push(it.clone());
        drop(view);
        log.tell(Op::Move(it.clone()));
        drop(log);
        unfinished.moves.push(it);
        unfinished.is_in_logs = true;
        true
    }

    /// Bring what was moved to all files that can be read, the logs as well,
    /// and then forget that it was, unless there is a file that cannot.
    pub(super) fn finish_moves(&self, unfinished: &mut Unfinished) -> Result<()> {
        if unfinished.moves.is_empty() {
            return Ok(());
        }
        // No file may change before the log says why.
        self.log.lock().write_out(self.settings.keep_free)?;
        let moves = unfinished.moves.clone();
        let segments = self.view.read().segments.clone();
        let mut result = Ok(());
        for old in segments.iter().filter(|old| is_due(&moves, old)) {
            match self.write_moved(unfinished, &moves, old) {
                // One that has to wait does not hold up the others.
                Err(error) if NotNow::is(&error) => result = result.and(Err(error)),
                done => done?,
            }
        }
        if unfinished.is_in_logs {
            let removes = moves.iter().any(|it| it.to.is_none());
            if removes {
                self.remove_set_aside()?;
            }
            while self.view.read().frozen.is_some() {
                self.empty_memory(unfinished, None)?;
            }
            self.empty_memory(unfinished, None)?;
            if removes {
                // A damaged log was set aside just now.
                self.remove_set_aside()?;
            }
            unfinished.is_in_logs = false;
        }
        let mut view = self.view.write();
        // Those that a file waits for that could not be written anew stay.
        unfinished.moves = needed(&moves, &view.segments, &unfinished.unread);
        view.moves.clone_from(&unfinished.moves);
        drop(view);
        result
    }

    /// Write `old` anew with the ids of after `moves`.
    fn write_moved(
        &self,
        unfinished: &mut Unfinished,
        moves: &[Move],
        old: &Arc<Segment>,
    ) -> Result<()> {
        self.room_for(old.size, 4)?;
        let mut about = About {
            number: self.next_number(),
            written_at: self.known_until(),
            ..old.about.clone()
        };
        about.replaces.push(old.about.number);
        about.replaces.extend(unfinished.left.keys());
        // The same attribute of two entities may meet.
        let mut entities: BTreeMap<Arc<str>, Vec<&Listed>> = BTreeMap::new();
        for listed in old.entities() {
            if let Some(id) = id_now(moves, old.about.number, &listed.id) {
                // Last the one that had the id already, which counts.
                let place = if id == listed.id { usize::MAX } else { 0 };
                let parts = entities.entry(id).or_default();
                parts.insert(place.min(parts.len()), listed);
            }
        }
        let is_day = about.is_sealed && about.kind == Kind::Detail;
        if is_day && entities.values().any(|parts| parts.len() > 1) {
            // Averages of two do not add up to those of one: they are
            // made again.
            about.replaces.push(about.source);
            about.source = about.number;
        }
        let entities = entities.into_iter().map(|(id, parts)| {
            let parts = parts.into_iter().map(|listed| whole(old, listed));
            together(id, parts)
        });
        let new = self.write(about, std::slice::from_ref(old), entities)?;
        self.replace(unfinished, vec![new], std::slice::from_ref(old))
    }

    fn remove_set_aside(&self) -> Result<()> {
        let files = self.disk.list()?;
        for (name, _) in files.iter().filter(|(name, _)| name.starts_with(DAMAGED)) {
            self.disk.remove(name)?;
        }
        self.disk.sync_folder()
    }

    // ---- from many files to few -------------------------------------------

    /// Have `new` in the place of `old`.
    fn replace(
        &self,
        unfinished: &mut Unfinished,
        new: Segments,
        old: &[Arc<Segment>],
    ) -> Result<()> {
        let gone: BTreeSet<u64> = old.iter().map(|segment| segment.about.number).collect();
        let mut view = self.view.write();
        view.segments
            .retain(|segment| !gone.contains(&segment.about.number));
        view.segments.extend(new);
        view.segments.sort_by_key(|segment| segment.about.number);
        drop(view);
        let files = old.iter().map(|segment| {
            let about = &segment.about;
            (about.number, about.name(), segment.is_damaged())
        });
        self.remove_files(files.collect(), &mut unfinished.left)
    }

    /// Remove files, or set them aside if they are damaged. What cannot be
    /// removed is `left`.
    fn remove_files(
        &self,
        files: Vec<(u64, String, bool)>,
        left: &mut BTreeMap<u64, String>,
    ) -> Result<()> {
        if files.is_empty() {
            return Ok(());
        }
        let mut result = Ok(());
        for (number, name, is_damaged) in files {
            let removed = if is_damaged {
                set_aside(&*self.disk, &name)
            } else {
                self.disk.remove(&name)
            };
            if let Err(error) = removed {
                left.insert(number, name);
                result = Err(error);
            }
        }
        result.and_then(|()| self.disk.sync_folder())
    }

    /// Put `sources` together to one file. `before` is for a day that is
    /// over: what was before it.
    fn combine(
        &self,
        unfinished: &Unfinished,
        mut about: About,
        sources: &[Arc<Segment>],
        before: Option<&Before>,
    ) -> Result<Arc<Segment>> {
        self.room_for(sources.iter().map(|source| source.size).sum(), 4)?;
        about
            .replaces
            .extend(sources.iter().map(|source| source.about.number));
        about.replaces.extend(unfinished.left.keys());
        let mut ids: BTreeSet<Arc<str>> = BTreeSet::new();
        for source in sources {
            ids.extend(source.entities().iter().map(|listed| listed.id.clone()));
        }
        if let Some(Before(Some(previous))) = before {
            // Also those that did nothing the whole day.
            ids.extend(previous.entities().iter().map(|listed| listed.id.clone()));
        }
        let start = about.first_day * DAY;
        let is_group = about.days > 1;
        let entities = ids.into_iter().filter_map(|id| {
            let mut entity = gather(&id, sources, is_group.then_some(start));
            if let Some(before) = before {
                if before.0.is_some() {
                    entity.opening = before.opening(&id);
                }
                entity.closing = closing(entity.opening.as_ref(), &entity.states);
                if entity.states.is_empty() && is_gone(entity.opening.as_ref()) {
                    return None;
                }
                if entity.descriptions.is_empty() {
                    entity.descriptions.extend(self.known_at(&id, start));
                }
            }
            Some(entity)
        });
        self.write(about, sources, entities)
    }

    /// What was known about the entity at the time `at`.
    fn known_at(&self, id: &str, at: i64) -> Option<(i64, Arc<Description>)> {
        let known = self.descriptions(id);
        let before = known.iter().rev().find(|(since, _)| *since <= at);
        before.or_else(|| known.first()).cloned()
    }

    /// Write files anew of which a part could not be read, without that part.
    fn repair(&self, unfinished: &mut Unfinished) -> Result<()> {
        let segments = self.view.read().segments.clone();
        for old in segments.into_iter().filter(|segment| segment.is_damaged()) {
            let about = About {
                number: self.next_number(),
                written_at: self.known_until(),
                ..old.about.clone()
            };
            let sources = [old];
            let new = self.rewrite(unfinished, about, &sources[0])?;
            self.replace(unfinished, vec![new], &sources)?;
        }
        Ok(())
    }

    fn rewrite(
        &self,
        unfinished: &Unfinished,
        mut about: About,
        old: &Arc<Segment>,
    ) -> Result<Arc<Segment>> {
        self.room_for(old.size, 4)?;
        about.replaces.push(old.about.number);
        about.replaces.extend(unfinished.left.keys());
        let entities = old.entities().iter();
        let entities = entities.map(|listed| whole(old, listed));
        self.write(about, std::slice::from_ref(old), entities)
    }

    /// Put the files of a day together that is not over, when there are many.
    fn put_together(&self, unfinished: &mut Unfinished) -> Result<()> {
        loop {
            let mut files: BTreeMap<(i64, u8), Segments> = BTreeMap::new();
            for segment in &self.view.read().segments {
                let about = &segment.about;
                if about.kind == Kind::Detail && !about.is_sealed {
                    let place = (about.first_day, about.level);
                    files.entry(place).or_default().push(segment.clone());
                }
            }
            let Some(((day, level), sources)) =
                files.into_iter().find(|(_, files)| files.len() >= FILES)
            else {
                return Ok(());
            };
            let mut about = self.about(Kind::Detail, day, 1);
            about.level = level.saturating_add(1);
            let new = self.combine(unfinished, about, &sources, None)?;
            self.replace(unfinished, vec![new], &sources)?;
        }
    }

    // ---- from details to averages -----------------------------------------

    /// Put the files of each day that is over together to one, and calculate
    /// its averages.
    fn close_days(&self, unfinished: &mut Unfinished, now: i64) -> Result<()> {
        let mut days: BTreeSet<i64> = BTreeSet::new();
        for segment in &self.view.read().segments {
            let about = &segment.about;
            if about.kind == Kind::Detail && is_over(about.first_day, now) {
                days.insert(about.first_day);
            }
        }
        for day in days.clone() {
            days.extend(self.quiet_days(day));
        }
        for day in days {
            let sources = self.details(day);
            let before = Before(self.previous(day));
            let sealed = match &sources[..] {
                [one] if one.about.is_sealed => Some(one.clone()),
                _ => None,
            };
            let detail = if let Some(one) = sealed.filter(|one| before.goes_on_in(one)) {
                one
            } else {
                let mut about = self.about(Kind::Detail, day, 1);
                about.is_sealed = true;
                about.source = about.number;
                about.replaces = self.averages_from(&sources);
                let new = self.combine(unfinished, about, &sources, Some(&before))?;
                self.replace(unfinished, vec![new.clone()], &sources)?;
                new
            };
            self.average(unfinished, &detail)?;
        }
        Ok(())
    }

    /// The numbers of details that are gone and from which there are averages
    /// yet, where one of `sources` was written in their place: for a move or a
    /// repair, or by a tidying that could not write the averages.
    fn averages_from(&self, sources: &[Arc<Segment>]) -> Vec<u64> {
        let segments = self.view.read().segments.clone();
        let averages = segments.iter().filter(|s| {
            let about = &s.about;
            about.kind != Kind::Detail && about.days == 1
        });
        let is_theirs = |number: &u64| {
            let mut sealed = sources.iter().filter(|source| source.about.is_sealed);
            sealed.any(|s| s.about.replaces.contains(number))
        };
        let numbers = averages.map(|s| s.about.source).filter(is_theirs);
        let numbers: BTreeSet<u64> = numbers.collect();
        numbers.into_iter().collect()
    }

    /// The days before `day` on which nothing changed at all although the home
    /// was there: they need a file that says so. A gap of more than a month
    /// is taken for a clock that was wrong.
    fn quiet_days(&self, day: i64) -> Range<i64> {
        let Some(before) = self.previous(day) else {
            return day..day;
        };
        let first = before.about.last_day() + 1;
        let was_there = before.entities().iter().any(|listed| {
            let closing = listed.closing.as_ref();
            closing.is_some_and(|closing| closing.value != Value::Nothing)
        });
        if was_there && day - first <= 31 {
            first..day
        } else {
            day..day
        }
    }

    /// The files with details of `day`, in the order of their numbers.
    pub(super) fn details(&self, day: i64) -> Segments {
        let segments = &self.view.read().segments;
        let is_of_day =
            |s: &&Arc<Segment>| s.about.kind == Kind::Detail && s.about.first_day == day;
        segments.iter().filter(is_of_day).cloned().collect()
    }

    /// The last file before `day` that says what was the state when it ended,
    /// `None` if a file from in between is missing.
    fn previous(&self, day: i64) -> Option<Arc<Segment>> {
        let view = self.view.read();
        let sealed = view.segments.iter();
        let sealed = sealed.filter(|s| s.about.is_sealed && s.about.kind != Kind::FiveMinutes);
        let before = sealed.filter(|s| s.about.last_day() < day);
        let last = before.max_by_key(|s| {
            (
                s.about.last_day(),
                s.about.kind == Kind::Detail,
                s.about.number,
            )
        })?;
        let is_missing = |(_, end): &(i64, i64)| *end > last.about.last_day() && *end < day;
        (!view.holes.iter().any(is_missing)).then(|| last.clone())
    }

    /// Have the averages of the day of which `detail` has the details.
    fn average(&self, unfinished: &mut Unfinished, detail: &Arc<Segment>) -> Result<()> {
        for kind in [Kind::FiveMinutes, Kind::Hours] {
            let segments = self.view.read().segments.clone();
            let is_from = |s: &&Arc<Segment>, source: u64| {
                s.about.kind == kind && s.about.days == 1 && s.about.source == source
            };
            let source = detail.about.source;
            if segments.iter().any(|s| is_from(&s, source)) {
                continue;
            }
            // Those that were made before something came late.
            let replaced = &detail.about.replaces;
            let old = segments.iter().filter(|s| {
                let is_of_day = s.about.first_day == detail.about.first_day;
                is_of_day && replaced.iter().any(|number| is_from(s, *number))
            });
            let old: Segments = old.cloned().collect();
            self.room_for(detail.size, 4)?;
            let mut about = self.about(kind, detail.about.first_day, 1);
            about.is_sealed = true;
            about.source = source;
            about.replaces = old.iter().map(|s| s.about.number).collect();
            about.replaces.extend(unfinished.left.keys());
            let entities = detail.entities().iter();
            let entities = entities.filter_map(|listed| self.averages(detail, listed, kind));
            let new = self.write(about, std::slice::from_ref(detail), entities)?;
            self.replace(unfinished, vec![new], &old)?;
        }
        Ok(())
    }

    /// The averages of one entity of `detail`, and for the averages of an hour
    /// the states that are no numbers.
    fn averages(&self, detail: &Segment, listed: &Listed, kind: Kind) -> Option<Entity> {
        let mut entity = whole(detail, listed);
        let day = detail.about.first_day;
        let known = entity.descriptions.last().map(|(_, known)| &**known);
        let width = kind.width();
        let start = day * DAY;
        let meter = Meter::of(known);
        let later = if width == HOUR {
            self.settings.zone.later(start)
        } else {
            0
        };
        let rule = Rule {
            meter,
            resets: if meter == Meter::Total {
                self.one(&listed.id).resets(meter, start, start + DAY)
            } else {
                Vec::new()
            },
            later,
        };
        entity.windows = windows_of(
            entity.opening.as_ref(),
            &entity.states,
            (start, start + DAY),
            width,
            &rule,
        );
        if width == HOUR {
            // And the first number after one that is none: it says until when
            // that was the state.
            let before = entity.opening.as_ref().map(|opening| &opening.value);
            let mut was_number = before.is_some_and(|value| value.number().is_some());
            entity.states.retain(|state| {
                let is_number = state.value.number().is_some();
                let stays = !(is_number && was_number);
                was_number = is_number;
                stays
            });
        } else {
            entity.states.clear();
            if entity.windows.is_empty() {
                return None;
            }
        }
        Some(entity)
    }

    /// Put the averages of old days together to files of many days.
    fn group(&self, unfinished: &mut Unfinished, now: i64) -> Result<()> {
        let settled = day_of(now) - i64::from(self.settings.keep.detail_days) - 2;
        let segments = self.view.read().segments.clone();
        let details: BTreeSet<i64> = segments
            .iter()
            .filter(|s| s.about.kind == Kind::Detail)
            .map(|s| s.about.first_day)
            .collect();
        for (kind, days) in GROUP {
            let mut groups: BTreeMap<i64, Segments> = BTreeMap::new();
            for segment in segments.iter().filter(|s| s.about.kind == kind) {
                let group = segment.about.first_day.div_euclid(days) * days;
                groups.entry(group).or_default().push(segment.clone());
            }
            for (first, mut sources) in groups {
                let end = first + days;
                let is_settled = end <= settled && details.range(first..end).next().is_none();
                if sources.len() < 2 || !is_settled {
                    continue;
                }
                sources.sort_by_key(|s| (s.about.first_day, s.about.number));
                let mut about = self.about(kind, first, days);
                about.is_sealed = true;
                for day in sources.iter().flat_map(|s| s.about.present_days()) {
                    about.add_day(day);
                }
                let new = self.combine(unfinished, about, &sources, None)?;
                self.replace(unfinished, vec![new], &sources)?;
            }
        }
        Ok(())
    }

    // ---- what goes --------------------------------------------------------

    /// Remove what is older than the settings say.
    fn expire(&self, now: i64) -> Result<()> {
        let policy = self.settings.keep.policy();
        let segments = self.view.read().segments.clone();
        let is_old = |segment: &&Arc<Segment>| {
            let about = &segment.about;
            let end = (about.last_day() + 1) * DAY;
            match (about.kind, policy.classify(end, now)) {
                (_, Disposition::KeepRaw) => false,
                (Kind::Detail, _) => is_averaged(&segments, about),
                (Kind::FiveMinutes, disposition) => {
                    disposition != Disposition::RollUp(FIVE_MINUTES)
                }
                (Kind::Hours, disposition) => disposition == Disposition::Evict,
            }
        };
        let old: Segments = segments.iter().filter(is_old).cloned().collect();
        self.drop_segments(&old)
    }

    fn drop_segments(&self, old: &[Arc<Segment>]) -> Result<()> {
        if old.is_empty() {
            return Ok(());
        }
        for segment in old {
            let about = &segment.about;
            let removed = self.disk.remove(&about.name());
            // Somebody else may have done it.
            removed.or_else(|error| match error.kind() {
                ErrorKind::NotFound => Ok(()),
                _ => Err(error),
            })?;
            let mut view = self.view.write();
            view.segments.retain(|s| s.about.number != about.number);
        }
        self.disk.sync_folder()
    }

    /// Remove files until all of them are within the limit: what was set
    /// aside, then the oldest details, then the oldest averages.
    fn keep_limit(&self) -> Result<()> {
        loop {
            let files = self.disk.list()?;
            let size: u64 = files.iter().map(|(_, size)| size).sum();
            if size <= self.settings.limit {
                return Ok(());
            }
            if let Some((name, _)) = files.iter().find(|(n, _)| n.starts_with(DAMAGED)) {
                self.disk.remove(name)?;
                self.disk.sync_folder()?;
                continue;
            }
            let segments = self.view.read().segments.clone();
            let oldest = segments.iter().min_by_key(|segment| {
                let about = &segment.about;
                let rank = match about.kind {
                    Kind::Detail if is_averaged(&segments, about) => 0,
                    Kind::FiveMinutes => 1,
                    Kind::Hours => 2,
                    // Of today, or of a day the averages of which could not
                    // be written.
                    Kind::Detail => 3,
                };
                (rank, about.first_day, about.number)
            });
            let Some(oldest) = oldest.cloned() else {
                return Ok(());
            };
            self.drop_segments(&[oldest])?;
        }
    }
}

const fn is_over(day: i64, now: i64) -> bool {
    now >= (day + 1) * DAY + LATE
}

/// Whether the averages of the details `about` are among `segments`.
fn is_averaged(segments: &[Arc<Segment>], about: &About) -> bool {
    let is_of_them =
        |s: &Arc<Segment>| s.about.kind == Kind::Hours && s.about.source == about.source;
    about.is_sealed && segments.iter().any(is_of_them)
}

/// What `hot` has of each entity on `day`.
fn entities_of(hot: &Hot, day: i64) -> impl Iterator<Item = Entity> {
    let (from, to) = (day * DAY, (day + 1) * DAY);
    hot.entities.iter().filter_map(move |(id, entity)| {
        let states = entity.states(from, to);
        let known = entity.descriptions();
        let before = known.iter().rposition(|(at, _)| *at <= from).unwrap_or(0);
        let mut descriptions = known.get(before..).unwrap_or_default().to_vec();
        descriptions.retain(|(at, _)| *at < to);
        let is_told = descriptions.iter().any(|(at, _)| *at >= from);
        if states.is_empty() && !is_told {
            return None;
        }
        if descriptions.is_empty() {
            // It was told later than what happened.
            descriptions.extend(known.first().cloned());
        }
        Some(Entity {
            id: id.clone(),
            descriptions,
            opening: None,
            closing: None,
            states,
            windows: Vec::new(),
        })
    })
}

/// All that `segment` has of an entity.
fn whole(segment: &Segment, listed: &Listed) -> Entity {
    Entity {
        id: listed.id.clone(),
        descriptions: listed.descriptions.clone(),
        opening: listed.opening.clone(),
        closing: listed.closing.clone(),
        states: segment.states(listed, i64::MIN, i64::MAX),
        windows: segment.windows(listed, i64::MIN, i64::MAX),
    }
}

/// What `sources` have of the entity `id`. For a file of many days `group` is
/// when the first one begins, and the sources are in the order of the days.
fn gather(id: &Arc<str>, sources: &[Arc<Segment>], group: Option<i64>) -> Entity {
    let mut entity = Entity {
        id: id.clone(),
        descriptions: Vec::new(),
        opening: None,
        closing: None,
        states: Vec::new(),
        windows: Vec::new(),
    };
    let mut states: Vec<(u64, Entry)> = Vec::new();
    for source in sources {
        let Some(listed) = source.entity(id) else {
            // It was gone on those days.
            entity.closing = None;
            continue;
        };
        let part = whole(source, listed);
        let number = source.about.number;
        entity.descriptions.extend(part.descriptions);
        entity.windows.extend(part.windows);
        states.extend(part.states.into_iter().map(|state| (number, state)));
        if let Some(opening) = part.opening {
            if group.is_none_or(|start| opening.since < start) {
                entity.opening.get_or_insert(opening);
            } else if opening.value.number().is_none() {
                // It is there already, unless the file it was in is not.
                let (at, value) = (opening.since, opening.value);
                states.push((0, Entry { at, value }));
            }
        }
        entity.closing = part.closing;
    }
    entity.states = in_order(states);
    entity.descriptions.sort_by_key(|(at, _)| *at);
    entity.descriptions.dedup_by(|b, a| a.1 == b.1);
    let known = entity.descriptions.last().map(|(_, known)| &**known);
    entity.windows = add_up(entity.windows, Meter::of(known));
    entity
}

/// The entity `id` with everything that `parts` have.
fn together(id: Arc<str>, parts: impl Iterator<Item = Entity>) -> Entity {
    let mut all = Entity {
        id,
        descriptions: Vec::new(),
        opening: None,
        closing: None,
        states: Vec::new(),
        windows: Vec::new(),
    };
    for part in parts {
        all.descriptions.extend(part.descriptions);
        all.opening = later(all.opening, part.opening);
        all.closing = later(all.closing, part.closing);
        all.states.extend(part.states);
        all.windows.extend(part.windows);
    }
    all.states = in_order(all.states.into_iter().map(|state| (0, state)).collect());
    all.descriptions.sort_by_key(|(at, _)| *at);
    all.descriptions.dedup_by(|b, a| a.1 == b.1);
    let known = all.descriptions.last().map(|(_, known)| &**known);
    all.windows = add_up(all.windows, Meter::of(known));
    all
}

/// Of two states of the same entity the one that counts: the later one, and
/// `b` of the same time, as [`in_order`] has it.
fn later(a: Option<Standing>, b: Option<Standing>) -> Option<Standing> {
    match (a, b) {
        (Some(a), Some(b)) => {
            let rank = |s: &Standing| (s.since, s.value != Value::Nothing);
            let (last, other) = if rank(&b) >= rank(&a) { (b, a) } else { (a, b) };
            let number = last.number.or(other.number);
            Some(Standing { number, ..last })
        }
        (a, b) => a.or(b),
    }
}

/// `states`, each with the number of its file, in the order of their times.
/// Of two at the same time the one with the higher number counts, and of the
/// same number the later one; that nothing is known counts only if there is no
/// other.
pub fn in_order(mut states: Vec<(u64, Entry)>) -> Vec<Entry> {
    states.sort_by_key(|(number, state)| (state.at, state.value != Value::Nothing, *number));
    let mut once: Vec<Entry> = Vec::with_capacity(states.len());
    for (_, state) in states {
        match once.last_mut() {
            Some(last) if last.at == state.at => *last = state,
            _ => once.push(state),
        }
    }
    once
}

/// `windows` in the order of their times. Two of the same time become one.
pub fn add_up(mut windows: Vec<Window>, meter: Meter) -> Vec<Window> {
    windows.sort_by_key(|window| window.start);
    let mut once: Vec<Window> = Vec::with_capacity(windows.len());
    for window in windows {
        match once.last_mut() {
            Some(last) if last.start == window.start => {
                let mut sum = Sum::new(meter);
                sum.add(last);
                sum.add(&window);
                // It was not known for longer than there is time.
                let covered = last.covered.max(window.covered);
                *last = Window {
                    covered,
                    ..sum.window(window.start).unwrap_or(window)
                };
            }
            _ => once.push(window),
        }
    }
    once
}

/// What is the state after `opening` and `states`.
pub fn closing(opening: Option<&Standing>, states: &[Entry]) -> Option<Standing> {
    let Some(last) = states.last() else {
        return opening.cloned();
    };
    let number = states.iter().rev().find_map(|state| state.value.number());
    Some(Standing {
        since: last.at,
        value: last.value.clone(),
        number: number.or_else(|| opening.and_then(|opening| opening.number)),
    })
}
