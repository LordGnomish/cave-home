// SPDX-License-Identifier: Apache-2.0
//! The log: what has happened since the last segment was written.
//!
//! See the documentation of [`crate::store`] for the format.

use super::bits::{ByteReader, ByteWriter};
use super::disk::{Disk, Output};
use super::value::{Description, Move, Number, Parts, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{Error, ErrorKind, Result};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// The version of every file this program writes, and the newest it reads.
pub const VERSION: u16 = 2;

/// The first bytes of a log.
const MAGIC: [u8; 4] = *b"CHHL";
/// The magic, the version, the number of the file and the checksum of all
/// that.
const HEADER: usize = 20;
/// The first bytes of a record.
const MARK: [u8; 2] = [0xCA, 0x5E];
/// The mark, the length of the content, the checksum and the number.
const RECORD: usize = 18;

/// Zeros that are written at once: a page. With more the kernel would keep the
/// file in larger pieces, and count a whole one for each save.
const ZEROS: usize = 1 << 12;
/// The most that goes into one record.
const MOST: usize = 1 << 18;

/// The name of a file that is not complete.
pub const UNFINISHED: &str = "unfinished-";
/// What the name of a log begins with. Its number follows.
pub const LOG: &str = "log-";

/// Something the store was told.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    State {
        entity: Arc<str>,
        at: i64,
        value: Value,
    },
    Describe {
        entity: Arc<str>,
        at: i64,
        description: Arc<Description>,
    },
    /// The clock was wrong: every state in this log and in those from the
    /// number `first` on was so many milliseconds later.
    Shift { first: u64, by: i64 },
    /// An entity has another id, or is taken out, with all that was told
    /// about it before.
    Move(Move),
}

/// The version as every file has it after its first four bytes, whatever the
/// version: the number, and the number with every bit turned round. So a
/// version that is damaged is not taken for a newer one.
pub const fn version() -> [u8; 4] {
    let [a, b] = VERSION.to_le_bytes();
    [a, b, !a, !b]
}

/// Whether a file with these bytes was written by a newer version of the
/// program, `None` if they are no version.
pub fn is_newer([a, b, c, d]: [u8; 4]) -> Option<bool> {
    ([!a, !b] == [c, d]).then(|| u16::from_le_bytes([a, b]) > VERSION)
}

/// What the records of a log say, each with its number.
pub type Records = Vec<(u64, Vec<Op>)>;

/// How a log could be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reading {
    /// Up to its end, or to where the power failed.
    Whole,
    /// Something in the middle of it is not what was written.
    Damaged,
    /// A newer version of the program wrote it.
    Newer,
}

/// The file that is written at the moment.
#[derive(Debug)]
struct Current {
    out: Box<dyn Output>,
    number: u64,
    /// Where the next record goes.
    at: usize,
    size: usize,
    /// The number an entity has in this file.
    entities: HashMap<Arc<str>, u64>,
}

/// Writes the log. A record holds all that was told since the last one, and
/// is brought to the disk at once: so a power cut finds one record at most
/// that is not whole, and it is the last.
#[derive(Debug)]
pub struct Log {
    disk: Arc<dyn Disk>,
    /// The room a log takes at once. It is written full of zeros first, so
    /// that what is added to it later needs no change in the lists of the
    /// file system: that would be several writes more, every second.
    room: usize,
    /// The number for the next file of the store.
    numbers: Arc<AtomicU64>,
    current: Option<Current>,
    /// Told and not on the disk yet.
    waiting: VecDeque<Op>,
    /// The number of the next record, by which a record that was written
    /// twice is known.
    record: u64,
    /// The logs there are, with their sizes.
    files: Vec<(u64, u64)>,
    /// The number the next log has.
    number: u64,
}

impl Log {
    pub fn new(disk: Arc<dyn Disk>, numbers: Arc<AtomicU64>, room: usize, record: u64) -> Self {
        let number = numbers.fetch_add(1, Ordering::Relaxed);
        Self {
            disk,
            room,
            numbers,
            current: None,
            waiting: VecDeque::new(),
            record,
            files: Vec::new(),
            number,
        }
    }

    pub fn tell(&mut self, op: Op) {
        self.waiting.push_back(op);
    }

    #[cfg(test)]
    pub fn waiting(&self) -> usize {
        self.waiting.len()
    }

    /// The number of the log that is written now.
    pub const fn number(&self) -> u64 {
        self.number
    }

    /// The logs there are, with their sizes.
    pub fn files(&self) -> &[(u64, u64)] {
        &self.files
    }

    /// Know of a log from before.
    pub fn add_file(&mut self, number: u64, size: u64) {
        self.files.push((number, size));
    }

    /// Go on in a new file. Returns the logs before it.
    pub fn next_file(&mut self) -> Vec<u64> {
        self.current = None;
        self.number = self.numbers.fetch_add(1, Ordering::Relaxed);
        self.files.iter().map(|(number, _)| *number).collect()
    }

    /// Know no more of the logs `gone`.
    pub fn leave_out(&mut self, gone: &[u64]) {
        self.files.retain(|(number, _)| !gone.contains(number));
    }

    /// Bring all that was told to the disk, on which `keep_free` bytes stay
    /// free.
    ///
    /// # Errors
    /// The disk did not take it. What it did not take is still
    /// [`waiting`](Self::waiting).
    pub fn write_out(&mut self, keep_free: u64) -> Result<()> {
        while !self.waiting.is_empty() {
            if let Err(error) = self.write_record(keep_free) {
                // Nobody knows what is at the end of the file now.
                if self.is_begun() {
                    self.next_file();
                }
                return Err(error);
            }
        }
        Ok(())
    }

    /// Whether there is a file with the number of the next one already.
    fn is_begun(&self) -> bool {
        self.files.iter().any(|(number, _)| *number == self.number)
    }

    fn write_record(&mut self, keep_free: u64) -> Result<()> {
        let mut current = self.current.take();
        let known = current.as_ref().map(|current| &current.entities);
        let mut content = Content::new(known);
        let mut taken = content.take(&self.waiting);
        let (mut bytes, mut new) = (content.bytes.0, content.new);
        let end = |current: &Current| current.at + RECORD + bytes.len();
        if current.as_ref().is_none_or(|it| end(it) > it.size) {
            if self.is_begun() {
                self.next_file();
            }
            // Its numbers for the entities begin anew.
            let mut content = Content::new(None);
            taken = content.take(&self.waiting);
            (bytes, new) = (content.bytes.0, content.new);
            current = Some(self.create(RECORD + bytes.len(), keep_free)?);
        }
        let Some(mut current) = current else {
            return Ok(());
        };
        let record = record(current.number, self.record, &bytes)?;
        current.out.write_at(current.at as u64, &record)?;
        current.out.sync()?;
        current.at += record.len();
        current.entities.extend(new);
        self.current = Some(current);
        self.record += 1;
        self.waiting.drain(..taken);
        Ok(())
    }

    /// The next file, with room for `len` bytes and more.
    fn create(&mut self, len: usize, keep_free: u64) -> Result<Current> {
        let size = self.room.max(HEADER + len);
        if self.disk.free()? < keep_free.saturating_add(size as u64) {
            return Err(ErrorKind::StorageFull.into());
        }
        let number = self.number;
        let unfinished = format!("{UNFINISHED}{number}");
        let created = self.fill(&unfinished, size);
        let out = match created {
            Ok(out) => out,
            Err(error) => {
                // It takes room that is needed.
                let _ = self.disk.remove(&unfinished);
                return Err(error);
            }
        };
        self.disk.rename(&unfinished, &log_name(number))?;
        self.files.push((number, size as u64));
        self.disk.sync_folder()?;
        Ok(Current {
            out,
            number,
            at: HEADER,
            size,
            entities: HashMap::new(),
        })
    }

    fn fill(&self, name: &str, size: usize) -> Result<Box<dyn Output>> {
        let mut out = self.disk.create(name)?;
        let zeros = vec![0; ZEROS];
        for at in (0..size).step_by(ZEROS) {
            out.write_at(at as u64, &zeros[..ZEROS.min(size - at)])?;
        }
        out.write_at(0, &header(self.number))?;
        out.sync()?;
        Ok(out)
    }
}

pub fn log_name(number: u64) -> String {
    format!("{LOG}{number:010}")
}

fn header(number: u64) -> [u8; HEADER] {
    let mut header = [0; HEADER];
    header[..4].copy_from_slice(&MAGIC);
    header[4..8].copy_from_slice(&version());
    header[8..16].copy_from_slice(&number.to_le_bytes());
    let sum = crc32fast::hash(&header[..16]);
    header[16..].copy_from_slice(&sum.to_le_bytes());
    header
}

/// The checksum of a record. The number of the file is in it, so that a
/// record from another file, which was in the same place, is none.
fn sum(file: u64, record: u64, content: &[u8]) -> u32 {
    let mut sum = crc32fast::Hasher::new();
    sum.update(&file.to_le_bytes());
    sum.update(&record.to_le_bytes());
    sum.update(content);
    sum.finalize()
}

fn record(file: u64, number: u64, content: &[u8]) -> Result<Vec<u8>> {
    let len = u32::try_from(content.len()).map_err(Error::other)?;
    let mut record = Vec::with_capacity(RECORD + content.len());
    record.extend(MARK);
    record.extend(len.to_le_bytes());
    record.extend(sum(file, number, content).to_le_bytes());
    record.extend(number.to_le_bytes());
    record.extend(content);
    Ok(record)
}

const ENTITY: u8 = 0;
const DESCRIBE: u8 = 1;
const SHIFT: u8 = 2;
const NOTHING: u8 = 3;
const DECIMAL: u8 = 4;
const FLOAT: u8 = 5;
const WORD: u8 = 6;
const MOVE: u8 = 7;

/// The content of a record.
struct Content<'a> {
    bytes: ByteWriter,
    /// The entities that have a number in the file already.
    known: Option<&'a HashMap<Arc<str>, u64>>,
    /// Those that get one in this record.
    new: HashMap<Arc<str>, u64>,
    /// The time before, from which the next one is told.
    at: i64,
}

impl<'a> Content<'a> {
    fn new(known: Option<&'a HashMap<Arc<str>, u64>>) -> Self {
        Self {
            bytes: ByteWriter::default(),
            known,
            new: HashMap::new(),
            at: 0,
        }
    }

    /// Take as many as fit. Returns how many.
    fn take(&mut self, ops: &VecDeque<Op>) -> usize {
        let mut taken = 0;
        for op in ops {
            if self.bytes.0.len() >= MOST {
                break;
            }
            self.push(op);
            taken += 1;
        }
        taken
    }

    fn push(&mut self, op: &Op) {
        match op {
            Op::State { entity, at, value } => {
                let entity = self.number(entity);
                match value {
                    Value::Nothing => self.about(NOTHING, entity, *at),
                    Value::Word(word) => {
                        self.about(WORD, entity, *at);
                        self.bytes.text(word);
                    }
                    Value::Number(number) => match number.parts() {
                        Parts::Decimal { digits, decimals } => {
                            self.about(DECIMAL, entity, *at);
                            self.bytes.0.push(decimals);
                            self.bytes.signed(digits);
                        }
                        Parts::Float(value) => {
                            self.about(FLOAT, entity, *at);
                            self.bytes.0.extend(value.to_le_bytes());
                        }
                    },
                }
            }
            Op::Describe {
                entity,
                at,
                description,
            } => {
                let entity = self.number(entity);
                self.about(DESCRIBE, entity, *at);
                for text in texts(description) {
                    // The length and one more, for a text that is there.
                    self.bytes.size(text.map_or(0, |text| text.len() + 1));
                    self.bytes.0.extend(text.unwrap_or("").as_bytes());
                }
            }
            Op::Move(it) => {
                self.bytes.0.push(MOVE);
                self.bytes.unsigned(it.before);
                self.bytes.signed(0);
                self.bytes.text(&it.from);
                // No id is empty.
                self.bytes.text(it.to.as_deref().unwrap_or(""));
            }
            Op::Shift { first, by } => {
                self.bytes.0.push(SHIFT);
                self.bytes.unsigned(*first);
                self.bytes.signed(*by);
            }
        }
    }

    fn about(&mut self, what: u8, entity: u64, at: i64) {
        self.bytes.0.push(what);
        self.bytes.unsigned(entity);
        self.bytes.signed(at.wrapping_sub(self.at));
        self.at = at;
    }

    /// The number of `entity`, which is written down the first time.
    fn number(&mut self, entity: &Arc<str>) -> u64 {
        let known = self.known.and_then(|known| known.get(entity));
        if let Some(number) = known.or_else(|| self.new.get(entity)) {
            return *number;
        }
        let number = (self.known.map_or(0, HashMap::len) + self.new.len()) as u64;
        self.bytes.0.push(ENTITY);
        self.bytes.unsigned(number);
        self.bytes.text(entity);
        self.new.insert(entity.clone(), number);
        number
    }
}

/// The texts of a description, in the order in which every file has them.
pub fn texts(description: &Description) -> [Option<&str>; 4] {
    [
        description.name.as_deref(),
        description.unit.as_deref(),
        description.device_class.as_deref(),
        description.state_class.as_deref(),
    ]
}

/// The records in the log `name`, each with its number and as far as they are
/// whole.
///
/// # Errors
/// The disk does not read the file.
pub fn read_log(disk: &dyn Disk, name: &str) -> Result<(Records, Reading)> {
    let size = disk.list()?.into_iter().find(|(known, _)| known == name);
    let (_, size) = size.ok_or(ErrorKind::NotFound)?;
    let size = usize::try_from(size).map_err(Error::other)?;
    let content = disk.open(name)?.read_at(0, size)?;
    Ok(read_records(&content))
}

fn read_records(content: &[u8]) -> (Records, Reading) {
    let number = match read_header(content) {
        Ok(number) => number,
        Err(reading) => return (Vec::new(), reading),
    };
    let mut records = Vec::new();
    let mut entities = HashMap::new();
    let mut reading = Reading::Whole;
    let mut at = HEADER;
    loop {
        if let Some((record, bytes, len)) = read_record(number, &content[at..]) {
            records.push((record, read_ops(bytes, &mut entities)));
            at += len;
            continue;
        }
        // The end, unless a whole record comes later: only the last one can
        // be torn by a power cut.
        let marks = content[at..].windows(2).enumerate().skip(1);
        let mut later = marks.filter(|(_, mark)| *mark == MARK);
        let next = later.find(|(skip, _)| read_record(number, &content[at + skip..]).is_some());
        let Some((skip, _)) = next else {
            return (records, reading);
        };
        reading = Reading::Damaged;
        at += skip;
    }
}

/// The number of the file.
fn read_header(content: &[u8]) -> std::result::Result<u64, Reading> {
    let mut bytes = ByteReader(content);
    let magic = bytes.array().ok_or(Reading::Damaged)?;
    let version = bytes.array().ok_or(Reading::Damaged)?;
    if magic != MAGIC {
        return Err(Reading::Damaged);
    }
    if is_newer(version) == Some(true) {
        return Err(Reading::Newer);
    }
    let number = bytes.array().map(u64::from_le_bytes);
    let number = number.ok_or(Reading::Damaged)?;
    let expected = content.get(16..HEADER);
    if expected == Some(&crc32fast::hash(&content[..16]).to_le_bytes()[..]) {
        Ok(number)
    } else {
        Err(Reading::Damaged)
    }
}

/// The number and the content of the record that `bytes` begins with, and how
/// long it is.
fn read_record(file: u64, bytes: &[u8]) -> Option<(u64, &[u8], usize)> {
    let mut reader = ByteReader(bytes);
    let mark: [u8; 2] = reader.array()?;
    let len = usize::try_from(u32::from_le_bytes(reader.array()?)).ok()?;
    let expected = u32::from_le_bytes(reader.array()?);
    let number = u64::from_le_bytes(reader.array()?);
    let content = reader.bytes(len)?;
    let is_whole = mark == MARK && sum(file, number, content) == expected;
    is_whole.then_some((number, content, RECORD + len))
}

/// What `content` says. An entity that was named in a record that is damaged
/// is not known, and what is said about it is left out.
fn read_ops(content: &[u8], entities: &mut HashMap<u64, Arc<str>>) -> Vec<Op> {
    let (mut ops, mut at) = (Vec::new(), 0);
    let mut bytes = ByteReader(content);
    while !bytes.is_empty() {
        if read_op(&mut bytes, entities, &mut at, &mut ops).is_none() {
            break;
        }
    }
    ops
}

/// Read what is said next. `None` if it makes no sense.
fn read_op(
    bytes: &mut ByteReader<'_>,
    entities: &mut HashMap<u64, Arc<str>>,
    at: &mut i64,
    ops: &mut Vec<Op>,
) -> Option<()> {
    let what = bytes.byte()?;
    let number = bytes.unsigned()?;
    if what == ENTITY {
        entities.insert(number, bytes.text()?.into());
        return Some(());
    }
    let by = bytes.signed()?;
    if what == SHIFT {
        ops.push(Op::Shift { first: number, by });
        return Some(());
    }
    if what == MOVE {
        let from = bytes.text()?.into();
        let to = Some(bytes.text()?).filter(|to| !to.is_empty());
        ops.push(Op::Move(Move {
            from,
            to: to.map(Arc::from),
            before: number,
        }));
        return Some(());
    }
    *at = at.wrapping_add(by);
    let entity = entities.get(&number).cloned();
    if what == DESCRIBE {
        let mut text = || {
            let len = bytes.size()?;
            let text = bytes.bytes(len.saturating_sub(1))?;
            let text = std::str::from_utf8(text).ok()?;
            Some((len > 0).then(|| Arc::from(text)))
        };
        let description = Arc::new(Description {
            name: text()?,
            unit: text()?,
            device_class: text()?,
            state_class: text()?,
        });
        ops.extend(entity.map(|entity| Op::Describe {
            entity,
            at: *at,
            description,
        }));
        return Some(());
    }
    let value = match what {
        NOTHING => Value::Nothing,
        DECIMAL => {
            let decimals = bytes.byte()?;
            Value::Number(Number::decimal(bytes.signed()?, decimals))
        }
        FLOAT => Value::Number(Number::from(f64::from_le_bytes(bytes.array()?))),
        WORD => Value::Word(bytes.text()?.into()),
        _ => return None,
    };
    ops.extend(entity.map(|entity| Op::State {
        entity,
        at: *at,
        value,
    }));
    Some(())
}
