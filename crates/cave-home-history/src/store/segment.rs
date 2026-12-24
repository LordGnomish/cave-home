// SPDX-License-Identifier: Apache-2.0
//! The segments: files that are written once, sorted by entity and time.
//!
//! See the documentation of [`crate::store`] for the format.

use super::bits::{ByteReader, ByteWriter};
use super::coding::{decode_states, decode_windows, encode_states, encode_windows};
use super::disk::{Disk, Input, Output};
use super::log::{UNFINISHED, VERSION, is_newer, texts, version};
use super::value::{Description, Entry, Value};
use super::window::{Standing, Window};
use std::collections::HashMap;
use std::io;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

/// The first and the last bytes of a segment.
const MAGIC: [u8; 4] = *b"CHHS";
/// The magic and the version.
const HEADER: usize = 8;
/// Where the index begins, how long it is, its checksum and the magic.
const TRAILER: usize = 20;
/// The most states or averages in a block.
const BLOCK: usize = 1024;
/// How much is written at once.
const CHUNK: usize = 1 << 18;

pub const DAY: i64 = 86_400_000;
pub const HOUR: i64 = 3_600_000;
pub const FIVE_MINUTES: i64 = 300_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// Every change of every state.
    Detail,
    /// Averages of five minutes.
    FiveMinutes,
    /// Averages of an hour, and the changes of what is no number.
    Hours,
}

impl Kind {
    /// What the beginning of an average is counted in, in a file of `version`.
    /// Hours were whole ones in version 1, and may begin at half past now.
    const fn step(self, version: u16) -> i64 {
        match self {
            Self::Hours if version > 1 => HOUR / 4,
            _ => self.width(),
        }
    }

    const ALL: [Self; 3] = [Self::Detail, Self::FiveMinutes, Self::Hours];

    const fn name(self) -> &'static str {
        match self {
            Self::Detail => "detail",
            Self::FiveMinutes => "fiveminutes",
            Self::Hours => "hours",
        }
    }

    /// How many milliseconds an average in it is of.
    pub const fn width(self) -> i64 {
        match self {
            Self::Detail | Self::FiveMinutes => FIVE_MINUTES,
            Self::Hours => HOUR,
        }
    }
}

/// What a segment says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct About {
    pub kind: Kind,
    /// No other file of the store has it. Of two states of an entity at the
    /// same time, that in the file with the higher number counts.
    pub number: u64,
    /// The first day in it, in days since 1970 in UTC.
    pub first_day: i64,
    /// 64 at most.
    pub days: i64,
    /// Of which of them there is something in it: a bit for each day, the
    /// lowest one for the first.
    pub present: u64,
    /// How often its content has been put together from smaller ones.
    pub level: u8,
    /// Whether the days are over, and [`Listed::opening`] and
    /// [`Listed::closing`] are known.
    pub is_sealed: bool,
    /// For averages of one day: the number of the detail they are from.
    pub source: u64,
    /// The time of the home when it was written.
    pub written_at: i64,
    /// The numbers of the files whose content is in this one. They are to be
    /// removed if they are still there.
    pub replaces: Vec<u64>,
}

impl About {
    pub fn name(&self) -> String {
        let (kind, day, days) = (self.kind.name(), self.first_day, self.days);
        format!("{kind}-{day}-{days}-{:010}", self.number)
    }

    /// The last day of which there is something in it.
    pub fn last_day(&self) -> i64 {
        self.present_days().last().unwrap_or(self.first_day)
    }

    /// The days of which there is something in it.
    pub fn present_days(&self) -> impl Iterator<Item = i64> {
        let present = self.present;
        let days = (self.first_day..).zip(0..u64::BITS);
        days.filter(move |(_, bit)| (present >> bit) & 1 == 1)
            .map(|(day, _)| day)
    }

    /// Say that there is something of `day` in it.
    pub fn add_day(&mut self, day: i64) {
        let bit = u32::try_from(day - self.first_day).unwrap_or(u32::MAX);
        self.present |= 1_u64.checked_shl(bit).unwrap_or(0);
    }
}

/// The kind, the first day, how many days and the number of the segment that
/// has this name, `None` if it is not the name of one.
pub fn read_name(name: &str) -> Option<(Kind, i64, i64, u64)> {
    let mut parts = name.split('-');
    let kind = parts.next()?;
    let kind = Kind::ALL.into_iter().find(|known| known.name() == kind)?;
    let (day, days) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    let number = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((kind, day, days, number))
}

/// What a segment has of one entity.
#[derive(Debug, Clone, PartialEq)]
pub struct Entity {
    pub id: Arc<str>,
    /// What was known about it, each from a time on.
    pub descriptions: Vec<(i64, Arc<Description>)>,
    pub opening: Option<Standing>,
    pub closing: Option<Standing>,
    pub states: Vec<Entry>,
    pub windows: Vec<Window>,
}

/// Where some of the states or averages of an entity are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Block {
    offset: u64,
    len: usize,
    sum: u32,
    first: i64,
    last: i64,
    count: usize,
}

/// What the index of a segment has of one entity.
#[derive(Debug)]
pub struct Listed {
    pub id: Arc<str>,
    pub descriptions: Vec<(i64, Arc<Description>)>,
    /// The state when the first day began.
    pub opening: Option<Standing>,
    /// The state when the last day was over.
    pub closing: Option<Standing>,
    states: Vec<Block>,
    windows: Vec<Block>,
}

impl Listed {
    /// The times of the first and the last state in it.
    pub fn span(&self) -> Option<(i64, i64)> {
        Some((self.states.first()?.first, self.states.last()?.last))
    }
}

/// Why a file cannot be used.
#[derive(Debug, thiserror::Error)]
pub enum Unreadable {
    /// It is not what was written.
    #[error("it is damaged")]
    Damaged,
    /// A newer version of the program wrote it.
    #[error("a newer version of cave-home wrote it")]
    Newer,
    /// The disk does not read it.
    #[error("{0}")]
    Disk(io::Error),
}

impl From<io::Error> for Unreadable {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::UnexpectedEof => Self::Damaged,
            _ => Self::Disk(error),
        }
    }
}

/// The words and texts of a file, each once.
#[derive(Debug, Default)]
struct Words {
    list: Vec<Arc<str>>,
    places: HashMap<Arc<str>, usize>,
}

impl Words {
    fn place(&mut self, word: &Arc<str>) -> usize {
        if let Some(place) = self.places.get(word) {
            return *place;
        }
        self.list.push(word.clone());
        self.places.insert(word.clone(), self.list.len() - 1);
        self.list.len() - 1
    }
}

/// Writes a segment. It has its name, and is there after a power cut, when it
/// is [finished](Self::finish).
#[derive(Debug)]
pub struct SegmentWriter<'a> {
    disk: &'a dyn Disk,
    out: Box<dyn Output>,
    about: About,
    words: Words,
    /// What the index says about the entities so far.
    entities: ByteWriter,
    count: usize,
    /// Not written yet.
    buffer: Vec<u8>,
    /// How much has been written.
    written: u64,
}

impl<'a> SegmentWriter<'a> {
    pub fn create(disk: &'a dyn Disk, about: About) -> io::Result<Self> {
        let out = disk.create(&format!("{UNFINISHED}{}", about.number))?;
        let mut buffer = Vec::with_capacity(CHUNK);
        buffer.extend(MAGIC);
        buffer.extend(version());
        Ok(Self {
            disk,
            out,
            about,
            words: Words::default(),
            entities: ByteWriter::default(),
            count: 0,
            buffer,
            written: 0,
        })
    }

    /// Add an entity. They come in the order of their ids.
    pub fn add(&mut self, entity: &Entity) -> io::Result<()> {
        self.count += 1;
        self.entities.text(&entity.id);
        self.entities.size(entity.descriptions.len());
        for (at, description) in &entity.descriptions {
            self.entities.signed(*at);
            for text in texts(description) {
                let place = text.map(|text| self.words.place(&text.into()) + 1);
                self.entities.size(place.unwrap_or(0));
            }
        }
        for standing in [&entity.opening, &entity.closing] {
            self.standing(standing.as_ref());
        }
        self.entities.size(entity.states.len().div_ceil(BLOCK));
        for states in entity.states.chunks(BLOCK) {
            let words = &mut self.words;
            let block = encode_states(states, &mut |word| words.place(word));
            let times = states.iter().map(|state| state.at);
            self.block(&block, times)?;
        }
        self.entities.size(entity.windows.len().div_ceil(BLOCK));
        for windows in entity.windows.chunks(BLOCK) {
            let block = encode_windows(
                windows,
                self.about.kind.step(VERSION),
                self.about.kind.width(),
            );
            let times = windows.iter().map(|window| window.start);
            self.block(&block, times)?;
        }
        Ok(())
    }

    fn standing(&mut self, standing: Option<&Standing>) {
        let Some(standing) = standing else {
            return self.entities.0.push(0);
        };
        self.entities.0.push(1);
        self.entities.signed(standing.since);
        let number = standing.number.map_or(Value::Nothing, Value::Number);
        for value in [&standing.value, &number] {
            // Two states in their usual form, each with its length.
            let state = [Entry {
                at: 0,
                value: value.clone(),
            }];
            let words = &mut self.words;
            let bytes = encode_states(&state, &mut |word| words.place(word));
            self.entities.size(bytes.len());
            self.entities.0.extend(bytes);
        }
    }

    fn block(
        &mut self,
        block: &[u8],
        times: impl DoubleEndedIterator<Item = i64> + ExactSizeIterator,
    ) -> io::Result<()> {
        let count = times.len();
        let (first, last) = ends(times);
        self.entities.size(block.len());
        self.entities.0.extend(crc32fast::hash(block).to_le_bytes());
        self.entities.signed(first);
        self.entities.signed(last - first);
        self.entities.size(count);
        self.write(block)
    }

    fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.buffer.extend(bytes);
        if self.buffer.len() >= CHUNK {
            self.empty_buffer()?;
        }
        Ok(())
    }

    fn empty_buffer(&mut self) -> io::Result<()> {
        self.out.write_at(self.written, &self.buffer)?;
        self.written += self.buffer.len() as u64;
        self.buffer.clear();
        Ok(())
    }

    /// Write the index, bring the file to the disk and give it its name.
    pub fn finish(mut self) -> Result<Segment, Unreadable> {
        let mut index = ByteWriter::default();
        let about = &self.about;
        index.0.push(match about.kind {
            Kind::Detail => 0,
            Kind::FiveMinutes => 1,
            Kind::Hours => 2,
        });
        index.unsigned(about.number);
        index.signed(about.first_day);
        index.signed(about.days);
        index.unsigned(about.present);
        index.0.push(about.level);
        index.0.push(u8::from(about.is_sealed));
        index.unsigned(about.source);
        index.signed(about.written_at);
        index.size(about.replaces.len());
        for number in &about.replaces {
            index.unsigned(*number);
        }
        index.size(self.words.list.len());
        for word in &self.words.list {
            index.text(word);
        }
        index.size(self.count);
        index.0.append(&mut self.entities.0);

        let at = self.written + self.buffer.len() as u64;
        let len = index.0.len() as u64;
        let sum = crc32fast::hash(&index.0);
        self.write(&index.0)?;
        let mut trailer = Vec::with_capacity(TRAILER);
        trailer.extend(at.to_le_bytes());
        // Four bytes are enough for an index.
        trailer.extend(&len.to_le_bytes()[..4]);
        trailer.extend(sum.to_le_bytes());
        trailer.extend(MAGIC);
        self.write(&trailer)?;
        self.empty_buffer()?;
        self.out.sync()?;
        let name = self.about.name();
        let unfinished = format!("{UNFINISHED}{}", self.about.number);
        self.disk.rename(&unfinished, &name)?;
        self.disk.sync_folder()?;
        Segment::open(self.disk, &name)
    }
}

fn ends(mut times: impl DoubleEndedIterator<Item = i64>) -> (i64, i64) {
    let first = times.next().unwrap_or(0);
    (first, times.next_back().unwrap_or(first))
}

/// The disk did not read a part of a file, and may do so the next time.
#[derive(Debug, thiserror::Error)]
#[error("a part of it cannot be read at the moment")]
pub struct NotNow;

impl NotNow {
    /// Whether `error` is about that.
    pub fn is(error: &io::Error) -> bool {
        let inner = error.get_ref();
        inner
            .and_then(|inner| inner.downcast_ref::<Self>())
            .is_some()
    }
}

/// So often the disk is asked for a block, once a minute, before it counts as
/// damaged.
const TRIES: u32 = 10;

/// A segment on the disk. Its index is in memory.
#[derive(Debug)]
pub struct Segment {
    pub about: About,
    /// The version of the program that wrote it.
    version: u16,
    /// How many bytes the file has.
    pub size: u64,
    file: Box<dyn Input>,
    words: Vec<Arc<str>>,
    entities: Vec<Listed>,
    /// Whether a block of it is not what was written.
    damaged: AtomicBool,
    /// Whether the disk did not read a block of it.
    unread: AtomicBool,
    /// How often in a row that was so when it was to be written anew.
    tries: AtomicU32,
}

impl Segment {
    pub fn open(disk: &dyn Disk, name: &str) -> Result<Self, Unreadable> {
        let size = disk.list()?.into_iter().find(|(known, _)| known == name);
        let size = size.map_or(0, |(_, size)| size);
        Self::open_sized(disk, name, size)
    }

    /// Open a file of which the size is known.
    pub fn open_sized(disk: &dyn Disk, name: &str, size: u64) -> Result<Self, Unreadable> {
        let file = disk.open(name)?;
        let mut header = [0; HEADER];
        header.copy_from_slice(&file.read_at(0, HEADER)?);
        let [a, b, c, d, version @ ..] = header;
        if [a, b, c, d] != MAGIC {
            return Err(Unreadable::Damaged);
        }
        if is_newer(version).ok_or(Unreadable::Damaged)? {
            return Err(Unreadable::Newer);
        }
        let end = size
            .checked_sub(TRAILER as u64)
            .ok_or(Unreadable::Damaged)?;
        let trailer = file.read_at(end, TRAILER)?;
        let place = read_trailer(&trailer, end).ok_or(Unreadable::Damaged)?;
        let index = file.read_at(place.offset, place.len)?;
        if crc32fast::hash(&index) != place.sum {
            return Err(Unreadable::Damaged);
        }
        let (about, words, entities) =
            read_index(&mut ByteReader(&index)).ok_or(Unreadable::Damaged)?;
        Ok(Self {
            about,
            version: u16::from_le_bytes([version[0], version[1]]),
            size,
            file,
            words,
            entities,
            damaged: AtomicBool::new(false),
            unread: AtomicBool::new(false),
            tries: AtomicU32::new(0),
        })
    }

    /// Whether `word` is anywhere in it.
    pub fn has_word(&self, word: &str) -> bool {
        self.words.iter().any(|known| &**known == word)
    }

    /// What it has of the entities, in the order of their ids.
    pub fn entities(&self) -> &[Listed] {
        &self.entities
    }

    pub fn entity(&self, id: &str) -> Option<&Listed> {
        let place = self
            .entities
            .binary_search_by(|listed| (*listed.id).cmp(id));
        self.entities.get(place.ok()?)
    }

    /// Whether a block of it could not be read. The others are as they were.
    pub fn is_damaged(&self) -> bool {
        self.damaged.load(Ordering::Relaxed)
    }

    /// The states of `entity` from `from` on and before `to`.
    pub fn states(&self, entity: &Listed, from: i64, to: i64) -> Vec<Entry> {
        let mut states = Vec::new();
        for block in overlapping(&entity.states, from, to) {
            states.extend(self.block_of_states(block).unwrap_or_default());
        }
        states.retain(|state| (from..to).contains(&state.at));
        states
    }

    /// The averages of `entity` that begin at `from` or later and before `to`.
    pub fn windows(&self, entity: &Listed, from: i64, to: i64) -> Vec<Window> {
        let mut windows = Vec::new();
        for block in overlapping(&entity.windows, from, to) {
            let (step, width) = (self.about.kind.step(self.version), self.about.kind.width());
            let decode = |bytes: &[u8]| decode_windows(bytes, block.count, step, width);
            windows.extend(self.read(block, decode).unwrap_or_default());
        }
        windows.retain(|window| (from..to).contains(&window.start));
        windows
    }

    fn block_of_states(&self, block: &Block) -> Option<Vec<Entry>> {
        self.read(block, |bytes| {
            decode_states(bytes, block.count, &self.words)
        })
    }

    /// What is in `block`. Without it, either the file is damaged, or the disk
    /// did not read it now: a cable that was loose for a moment is no reason to
    /// give up what is there.
    fn read<T>(&self, block: &Block, decode: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
        let read = || self.file.read_at(block.offset, block.len);
        let bytes = match read().or_else(|_| read()) {
            Ok(bytes) => Some(bytes),
            // The file is too short.
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => None,
            Err(_) => {
                self.unread.store(true, Ordering::Relaxed);
                return None;
            }
        };
        let whole = bytes.filter(|bytes| crc32fast::hash(bytes) == block.sum);
        let decoded = whole.and_then(|bytes| decode(&bytes));
        if decoded.is_none() {
            self.damaged.store(true, Ordering::Relaxed);
        }
        decoded
    }

    /// Somebody is going to write its content to another file, and asks
    /// [`all_read`](Self::all_read) before this one goes.
    pub fn begin_reading(&self) {
        self.unread.store(false, Ordering::Relaxed);
    }

    /// Whether the disk has read everything since then. What it does not read
    /// [`TRIES`] times in a row counts as damaged: the rest cannot wait for it
    /// for ever.
    ///
    /// # Errors
    /// It has not, and it is worth another try.
    pub fn all_read(&self) -> io::Result<()> {
        if !self.unread.swap(false, Ordering::Relaxed) {
            self.tries.store(0, Ordering::Relaxed);
            return Ok(());
        }
        if self.tries.fetch_add(1, Ordering::Relaxed) + 1 < TRIES {
            return Err(io::Error::other(NotNow));
        }
        self.damaged.store(true, Ordering::Relaxed);
        Ok(())
    }
}

/// The blocks that may have something from `from` on and before `to`.
fn overlapping(blocks: &[Block], from: i64, to: i64) -> impl Iterator<Item = &Block> {
    let is_in = move |block: &&Block| block.first < to && block.last >= from;
    blocks.iter().filter(is_in)
}

/// Where the index is, if it ends at `end`.
fn read_trailer(trailer: &[u8], end: u64) -> Option<Block> {
    let mut trailer = ByteReader(trailer);
    let offset = u64::from_le_bytes(trailer.array()?);
    let len = u32::from_le_bytes(trailer.array()?);
    let sum = u32::from_le_bytes(trailer.array()?);
    let is_whole = trailer.array() == Some(MAGIC) && offset.checked_add(len.into()) == Some(end);
    is_whole.then_some(Block {
        offset,
        len: usize::try_from(len).ok()?,
        sum,
        first: 0,
        last: 0,
        count: 0,
    })
}

type Index = (About, Vec<Arc<str>>, Vec<Listed>);

fn read_index(bytes: &mut ByteReader<'_>) -> Option<Index> {
    let about = About {
        kind: *Kind::ALL.get(usize::from(bytes.byte()?))?,
        number: bytes.unsigned()?,
        first_day: bytes.signed()?,
        days: bytes.signed()?,
        present: bytes.unsigned()?,
        level: bytes.byte()?,
        is_sealed: bytes.byte()? == 1,
        source: bytes.unsigned()?,
        written_at: bytes.signed()?,
        replaces: (0..bytes.count()?)
            .map(|_| bytes.unsigned())
            .collect::<Option<_>>()?,
    };
    let words: Vec<Arc<str>> = (0..bytes.count()?)
        .map(|_| bytes.text().map(Arc::from))
        .collect::<Option<_>>()?;
    let mut offset = HEADER as u64;
    let entities = (0..bytes.count()?)
        .map(|_| read_entity(bytes, &words, &mut offset))
        .collect::<Option<_>>()?;
    Some((about, words, entities))
}

fn read_entity(bytes: &mut ByteReader<'_>, words: &[Arc<str>], offset: &mut u64) -> Option<Listed> {
    let id = bytes.text()?.into();
    let descriptions = (0..bytes.count()?)
        .map(|_| {
            let at = bytes.signed()?;
            let mut text = || match bytes.size()? {
                0 => Some(None),
                place => words.get(place - 1).cloned().map(Some),
            };
            let description = Description {
                name: text()?,
                unit: text()?,
                device_class: text()?,
                state_class: text()?,
            };
            Some((at, Arc::new(description)))
        })
        .collect::<Option<_>>()?;
    let (mut opening, mut closing) = (None, None);
    for standing in [&mut opening, &mut closing] {
        if bytes.byte()? == 1 {
            *standing = Some(read_standing(bytes, words)?);
        }
    }
    Some(Listed {
        id,
        descriptions,
        opening,
        closing,
        states: read_blocks(bytes, offset)?,
        windows: read_blocks(bytes, offset)?,
    })
}

fn read_standing(bytes: &mut ByteReader<'_>, words: &[Arc<str>]) -> Option<Standing> {
    let since = bytes.signed()?;
    let mut value = || -> Option<Value> {
        let len = bytes.size()?;
        let state = decode_states(bytes.bytes(len)?, 1, words)?.pop()?;
        Some(state.value)
    };
    Some(Standing {
        since,
        value: value()?,
        number: value()?.number(),
    })
}

/// The blocks of an entity, which come one after the other from `offset` on.
fn read_blocks(bytes: &mut ByteReader<'_>, offset: &mut u64) -> Option<Vec<Block>> {
    (0..bytes.count()?)
        .map(|_| {
            let len = bytes.size()?;
            let sum = u32::from_le_bytes(bytes.array()?);
            let first = bytes.signed()?;
            let block = Block {
                offset: *offset,
                len,
                sum,
                first,
                last: first.checked_add(bytes.signed()?)?,
                count: bytes.size().filter(|count| *count <= BLOCK)?,
            };
            *offset = offset.checked_add(len as u64)?;
            Some(block)
        })
        .collect()
}
