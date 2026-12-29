// SPDX-License-Identifier: Apache-2.0
//! A device made of the parts of this crate.
//!
//! It waits to be added to a home, joins it, answers questions, does what it is
//! told and says what changes. It keeps to the Matter core specification where
//! the hub could notice.

use super::factory::Product;
use super::{TestError, TestResult};
use crate::case::{Answer, Responder, Resumption};
use crate::client::PATIENCE;
use crate::crypto::KeyPair;
use crate::der::{self, item};
use crate::discovery::{Announcement, Kind, Network};
use crate::error::MatterError;
use crate::handshake::{ESTABLISHED, opcode as steps};
use crate::identity::Membership;
use crate::im::{Attribute, Command, INTERACTION, opcode, status_of, status_response};
use crate::link::{Exchange, Link, NewSession, SECURE_CHANNEL, STATUS_REPORT, Session};
use crate::message::Payload;
use crate::pase::{Device as Waiting, PbkdfParameters};
use crate::session::Timing;
use crate::spake2p::Knowledge;
use crate::tlv::Value;
use parking_lot::Mutex;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

pub const PASSCODE: u32 = 20_202_021;
pub const DISCRIMINATOR: u16 = 3840;
/// The passcode and the discriminator on the box.
pub const DIGITS: &str = "34970112332";

const LOCAL: &str = "127.0.0.1:0";

/// So long may a report be before the rest goes into the next one.
const LONGEST_REPORT: usize = 900;

const QUICK: Timing = Timing {
    idle_ms: 100,
    active_ms: 100,
    threshold_ms: 4000,
};

/// One of many attributes of an endpoint.
#[must_use]
pub const fn at(endpoint: u16, cluster: u32, attribute: u32) -> Attribute {
    Attribute {
        endpoint,
        cluster,
        attribute,
    }
}

/// What a device can do in another way than others.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Habit {
    /// It answers with a request it has made for somebody else.
    OldRequest,
    /// It signs that request for another conversation.
    SignsForOthers,
    /// It ends each session as soon as somebody listens to it.
    EndsAll,
    /// It thinks for a second before it asks for its certificate, and before it
    /// says how it is.
    Slow,
    /// It belongs to the home, and its first word about that gets lost.
    LosesLastAnswer,
    /// When it is asked for that word once more, it has no time.
    BusyAfterThat,
    /// Somebody has to agree to its terms before it belongs to a home.
    WantsConsent,
}

/// What a device keeps when it is without power.
#[derive(Clone)]
pub struct Memory {
    pub attributes: BTreeMap<Attribute, Value>,
    product: Arc<Product>,
    member: Option<Membership>,
    resumptions: Vec<Resumption>,
    next_event: u64,
    events: Vec<Value>,
    /// How many seconds it is silent at most.
    latest: u16,
    /// What it does in another way than others.
    pub habits: BTreeSet<Habit>,
    /// How long whoever talks to it has to wait before he says it again.
    pause_ms: u32,
    /// Where it says that it is, if it is reached by a detour.
    pub seen_at: Option<SocketAddr>,
    /// What it does not tell, and the status it says instead.
    pub hides: BTreeMap<Attribute, u8>,
    /// Whether it is in the home of somebody else as well. That is number 1 of
    /// its homes, and ours number 2.
    pub has_other_home: bool,
    /// Why it takes no other home, as the number it says then.
    pub has_no_room_for_us: Option<u8>,
    /// The number it is told by while it waits ([`DISCRIMINATOR`]).
    pub discriminator: u16,
}

struct State {
    memory: Memory,
    /// Whether it waits for somebody who knows its code.
    is_waiting: bool,
    sessions: HashMap<u16, Session>,
    /// The one that was opened with the code.
    opened: Option<Session>,
    subscriptions: HashMap<u32, Session>,
    heard: Vec<(Command, Value)>,
    written: Vec<(Attribute, Value)>,
    refuses: HashMap<(u32, u32), u8>,
    /// What it is given while it is added.
    new_key: Option<KeyPair>,
    new_root: Option<Vec<u8>>,
    new_member: Option<Membership>,
    challenge: [u8; 16],
    /// What it is told by whoever has seen that its code is another one.
    told: Option<Vec<u8>>,
    asked: usize,
    given_up: usize,
    /// How many paths each question for some attributes had.
    questions: Vec<usize>,
    /// How long it may be silent, for whoever has subscribed last.
    wanted: u16,
    full: usize,
    resumed: usize,
}

struct Shared {
    link: Link,
    network: Network,
    state: Mutex<State>,
}

/// A device that runs.
pub struct Device {
    shared: Arc<Shared>,
    running: JoinHandle<()>,
}

fn named(fields: impl IntoIterator<Item = (u8, Value)>) -> Value {
    Value::structure(fields.into_iter().map(|(name, value)| (name, Some(value))))
}

fn device_types(types: &[u32]) -> Value {
    let one = |kind: &u32| named([(0, Value::from(*kind)), (1, Value::from(1_u8))]);
    Value::Array(types.iter().map(one).collect())
}

impl Memory {
    /// A device without anything but itself.
    ///
    /// # Errors
    /// It cannot be done, and the test is over.
    pub fn new(maker: u16, model: u16) -> TestResult<Self> {
        let attributes = BTreeMap::from([
            (at(0, 0x1D, 0), device_types(&[0x16])),
            (at(0, 0x1D, 3), Value::Array(vec![])),
            (at(0, 0x28, 1), Value::from("Example Works")),
            (at(0, 0x28, 2), Value::from(maker)),
            (at(0, 0x28, 3), Value::from("Example Lamp")),
            (at(0, 0x28, 4), Value::from(model)),
            (at(0, 0x28, 5), Value::from("")),
            (at(0, 0x28, 8), Value::from("v2")),
            (at(0, 0x28, 10), Value::from("1.4.0")),
            (at(0, 0x28, 15), Value::from("SN-0001")),
            (at(0, 0x3E, 5), Value::from(2_u8)),
            (at(0, 0x30, 0), Value::from(0_u64)),
            (at(0, 0x30, 3), Value::from(2_u8)),
        ]);
        Ok(Self {
            attributes,
            product: Arc::new(Product::new(maker, model)?),
            member: None,
            resumptions: Vec::new(),
            next_event: 1,
            events: Vec::new(),
            latest: 60,
            habits: BTreeSet::new(),
            pause_ms: 100,
            seen_at: None,
            hides: BTreeMap::new(),
            has_other_home: true,
            has_no_room_for_us: None,
            discriminator: DISCRIMINATOR,
        })
    }

    /// With one more endpoint, which is of the kinds `types`.
    #[must_use]
    pub fn with(
        mut self,
        endpoint: u16,
        types: &[u32],
        attributes: impl IntoIterator<Item = (u32, u32, Value)>,
    ) -> Self {
        self.attributes
            .insert(at(endpoint, 0x1D, 0), device_types(types));
        self.attributes
            .insert(at(endpoint, 0x1D, 3), Value::Array(vec![]));
        if let Some(Value::Array(parts)) = self.attributes.get_mut(&at(0, 0x1D, 3)) {
            parts.push(Value::from(endpoint));
        }
        for (cluster, attribute, value) in attributes {
            self.attributes
                .insert(at(endpoint, cluster, attribute), value);
        }
        self
    }

    /// A lamp with brightness, colours and white.
    ///
    /// # Errors
    /// It cannot be done, and the test is over.
    pub fn lamp() -> TestResult<Self> {
        Ok(Self::new(0xFFF1, 0x8000)?.with(
            1,
            &[0x010D],
            [
                (6, 0, Value::Bool(false)),
                (8, 0, Value::from(254_u8)),
                (8, 2, Value::from(1_u8)),
                (8, 3, Value::from(254_u8)),
                (0x300, 0, Value::from(0_u8)),
                (0x300, 1, Value::from(0_u8)),
                (0x300, 3, Value::from(24_939_u16)),
                (0x300, 4, Value::from(24_701_u16)),
                (0x300, 7, Value::from(250_u16)),
                (0x300, 8, Value::from(2_u8)),
                (0x300, 0x400A, Value::from(0x19_u16)),
                (0x300, 0x400B, Value::from(153_u16)),
                (0x300, 0x400C, Value::from(500_u16)),
            ],
        ))
    }

    /// The same, and it says something every second, so that a test need not
    /// wait for a minute to notice that it does not.
    #[must_use]
    pub fn talkative(self) -> Self {
        Self { latest: 1, ..self }
    }

    /// The same, and whoever gets no answer has to wait for long before he
    /// tries again.
    #[must_use]
    pub fn patient(self) -> Self {
        Self {
            pause_ms: 5000,
            ..self
        }
    }

    #[must_use]
    pub fn product(&self) -> &Product {
        &self.product
    }
}

impl State {
    fn give_up(&mut self) {
        self.given_up += 1;
        self.new_member = None;
        self.new_root = None;
        self.new_key = None;
    }

    fn stay(&mut self) {
        self.memory.member = self.new_member.take();
        self.is_waiting = false;
    }
}

impl Device {
    /// Switch it on. `network` is where it says that it is there.
    ///
    /// # Errors
    /// It cannot be done, and the test is over.
    pub async fn start(memory: Memory, network: &Network) -> TestResult<Self> {
        let (link, calls) = Link::open(LOCAL.parse()?).await?;
        let state = State {
            is_waiting: memory.member.is_none(),
            memory,
            sessions: HashMap::new(),
            opened: None,
            subscriptions: HashMap::new(),
            heard: Vec::new(),
            written: Vec::new(),
            refuses: HashMap::new(),
            new_key: None,
            new_root: None,
            new_member: None,
            challenge: [0; 16],
            told: None,
            asked: 0,
            questions: Vec::new(),
            wanted: 0,
            given_up: 0,
            full: 0,
            resumed: 0,
        };
        let shared = Arc::new(Shared {
            link,
            network: network.clone(),
            state: Mutex::new(state),
        });
        shared.announce()?;
        let running = tokio::spawn(serve(shared.clone(), calls));
        Ok(Self { shared, running })
    }

    /// Cut its power. What it keeps can be started again, somewhere else.
    ///
    /// # Errors
    /// It cannot be done, and the test is over.
    pub async fn stop(self) -> TestResult<Memory> {
        self.running.abort();
        let _ = self.running.await;
        let mut shared = self.shared;
        for _ in 0..500 {
            // Nobody who still waits for the hub holds it for ever.
            shared.state.lock().sessions.clear();
            shared.state.lock().opened = None;
            shared.state.lock().subscriptions.clear();
            match Arc::try_unwrap(shared) {
                Ok(shared) => return Ok(shared.state.into_inner().memory),
                Err(still) => shared = still,
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        Err("somebody still uses the device".into())
    }

    #[must_use]
    pub fn get(&self, at: Attribute) -> Option<Value> {
        self.shared.state.lock().memory.attributes.get(&at).cloned()
    }

    /// Something has changed at the device itself.
    pub async fn set(&self, at: Attribute, value: Value) {
        self.shared.change(vec![(at, value)]).await;
    }

    /// Something has happened at the device.
    pub async fn happens(&self, endpoint: u16, cluster: u32, event: u32, data: Value) {
        self.shared.happens(endpoint, cluster, event, data).await;
    }

    /// Tell once more what has happened last.
    pub async fn says_it_again(&self) {
        let last = self.shared.state.lock().memory.events.last().cloned();
        let report = last.map(|event| named([(1, event)]));
        self.shared.tell(vec![], report.into_iter().collect()).await;
    }

    /// The commands it was given, without those of whoever adds it to a home.
    #[must_use]
    pub fn heard(&self) -> Vec<(Command, Value)> {
        let state = self.shared.state.lock();
        let is_use = |(command, _): &&(Command, Value)| command.endpoint != 0;
        state.heard.iter().filter(is_use).cloned().collect()
    }

    #[must_use]
    pub fn written(&self) -> Vec<(Attribute, Value)> {
        self.shared.state.lock().written.clone()
    }

    /// Answer this command with `status` and do nothing, or do it again with 0.
    pub fn refuse(&self, cluster: u32, command: u32, status: u8) {
        let mut state = self.shared.state.lock();
        state.refuses.insert((cluster, command), status);
        state.refuses.retain(|_, status| *status != 0);
    }

    /// Whether it belongs to a home.
    #[must_use]
    pub fn is_member(&self) -> bool {
        self.shared.state.lock().memory.member.is_some()
    }

    /// How often somebody has said that he knows the code, and how often
    /// whoever did has given up.
    #[must_use]
    pub fn tries(&self) -> (usize, usize) {
        let state = self.shared.state.lock();
        (state.asked, state.given_up)
    }

    /// What it was told when somebody had another code.
    #[must_use]
    pub fn was_told(&self) -> Option<Vec<u8>> {
        self.shared.state.lock().told.clone()
    }

    /// Where it really is.
    ///
    /// # Errors
    /// It cannot be done, and the test is over.
    pub fn address(&self) -> TestResult<SocketAddr> {
        Ok(self.shared.link.address()?)
    }

    /// Whether it is still in the home of somebody else.
    #[must_use]
    pub fn has_other_home(&self) -> bool {
        self.shared.state.lock().memory.has_other_home
    }

    /// Be too busy to tell this.
    pub fn hide(&self, at: Attribute) {
        self.hide_with(at, BUSY);
    }

    /// Say `status` in place of this.
    pub fn hide_with(&self, at: Attribute, status: u8) {
        let mut state = self.shared.state.lock();
        state.memory.hides.insert(at, status);
    }

    /// How many paths each question had that it was asked for some attributes.
    #[must_use]
    pub fn questions(&self) -> Vec<usize> {
        self.shared.state.lock().questions.clone()
    }

    /// Have the time to tell everything again.
    pub fn hide_nothing(&self) {
        self.shared.state.lock().memory.hides.clear();
    }

    /// How many seconds it may be silent.
    #[must_use]
    pub fn may_be_silent(&self) -> u16 {
        self.shared.state.lock().wanted
    }

    /// Say something for a subscription that nobody has asked for.
    ///
    /// # Errors
    /// It cannot be done, and the test is over.
    pub async fn say_unasked(&self, at: Attribute, value: Value) -> TestResult {
        let all = self.shared.state.lock().subscriptions.clone();
        let (id, session) = all.into_iter().next().ok_or("nobody listens")?;
        let mut call = session.exchange()?;
        let report = attribute_report(at, value);
        send_report(&mut call, Some(id + 1), vec![report], vec![]).await
    }

    /// How many sessions were made with certificates, and how many went on from
    /// an earlier one.
    #[must_use]
    pub fn sessions(&self) -> (usize, usize) {
        let state = self.shared.state.lock();
        (state.full, state.resumed)
    }

    /// Forget all sessions without saying so.
    pub fn forget_sessions(&self) {
        let mut state = self.shared.state.lock();
        state.memory.resumptions.clear();
        state.subscriptions.clear();
    }

    /// End all sessions, and say so.
    pub async fn end_sessions(&self) {
        let all = std::mem::take(&mut self.shared.state.lock().sessions);
        for session in all.into_values() {
            session.close().await;
        }
    }

    /// Whether somebody is kept up to date.
    pub fn is_watched(&self) -> bool {
        let state = self.shared.state.lock();
        state.subscriptions.values().any(Session::is_open)
    }
}

/// In the place of a status: say nothing at all.
pub const NO_ANSWER: u8 = 0xFF;

/// What a command is answered with: the number and the fields of another one,
/// nothing, or a status that says why not.
type Answered = Result<Option<(u32, Value)>, u8>;

/// Take in calls, and look after those who want to be kept up to date.
async fn serve(shared: Arc<Shared>, mut calls: mpsc::Receiver<Exchange>) {
    let mut tasks = tokio::task::JoinSet::new();
    let second = Duration::from_secs(1);
    let latest = second * u32::from(shared.state.lock().memory.latest);
    let mut silence = tokio::time::interval(latest.mul_f64(0.6));
    silence.tick().await;
    loop {
        tokio::select! {
            call = calls.recv() => {
                let Some(call) = call else { return };
                let shared = shared.clone();
                tasks.spawn(async move {
                    // What goes wrong is seen at the hub.
                    let _ = shared.answer(call).await;
                });
            }
            _ = silence.tick() => {
                let shared = shared.clone();
                tasks.spawn(async move { shared.tell(vec![], vec![]).await });
            }
            Some(_) = tasks.join_next() => {}
        }
    }
}

fn matches(path: &Value, one: Attribute) -> bool {
    let is = |name, number: u32| {
        let wanted = path.get(name).and_then(Value::number::<u32>);
        wanted.is_none_or(|wanted| wanted == number)
    };
    is(2, one.endpoint.into()) && is(3, one.cluster) && is(4, one.attribute)
}

fn attribute_report(one: Attribute, value: Value) -> Value {
    let path = Value::list([
        (2, Some(Value::from(one.endpoint))),
        (3, Some(Value::from(one.cluster))),
        (4, Some(Value::from(one.attribute))),
    ]);
    let data = named([(0, Value::from(1_u32)), (1, path), (2, value)]);
    named([(1, data)])
}

/// It has no time at the moment (8.10).
const BUSY: u8 = 0x9C;

/// It does not say how it is, for the reason `status`.
fn hidden(one: Attribute, status: u8) -> Value {
    let path = Value::list([
        (2, Some(Value::from(one.endpoint))),
        (3, Some(Value::from(one.cluster))),
        (4, Some(Value::from(one.attribute))),
    ]);
    let status = named([(0, Value::from(status))]);
    named([(0, named([(0, path), (1, status)]))])
}

fn success() -> Value {
    named([(0, Value::from(0_u8))])
}

impl Shared {
    /// What it calls itself while it waits to be added.
    fn waits_as(&self) -> Result<String, MatterError> {
        Ok(format!("{:016X}", self.link.address()?.port()))
    }

    fn has(&self, habit: Habit) -> bool {
        self.state.lock().memory.habits.contains(&habit)
    }

    fn place(&self) -> Result<SocketAddr, MatterError> {
        let seen_at = self.state.lock().memory.seen_at;
        seen_at.map_or_else(|| self.link.address(), Ok)
    }

    fn announce_member(&self, member: &Membership) -> Result<(), MatterError> {
        let home = u64::from_be_bytes(member.home_name()?);
        let pause = self.state.lock().memory.pause_ms.to_string();
        let device = Announcement {
            instance: format!("{home:016X}-{:016X}", member.node()),
            addresses: vec![self.place()?],
            text: BTreeMap::from([("SII".into(), pause.clone()), ("SAI".into(), pause)]),
        };
        self.network.announce(Kind::Member, device);
        Ok(())
    }

    fn announce(&self) -> Result<(), MatterError> {
        let addresses = vec![self.place()?];
        let (member, waiting) = {
            let state = self.state.lock();
            let product = || state.memory.product.clone();
            (state.memory.member.clone(), state.is_waiting.then(product))
        };
        if let Some(member) = member {
            self.announce_member(&member)?;
        }
        if let Some(product) = waiting {
            let number = self.state.lock().memory.discriminator;
            let text = BTreeMap::from([
                ("D".to_owned(), number.to_string()),
                ("CM".to_owned(), "1".to_owned()),
                (
                    "VP".to_owned(),
                    format!("{}+{}", product.maker, product.model),
                ),
            ]);
            self.network.announce(
                Kind::Waiting,
                Announcement {
                    instance: self.waits_as()?,
                    addresses,
                    text,
                },
            );
        }
        Ok(())
    }

    async fn answer(&self, mut call: Exchange) -> TestResult {
        let first = call.receive(PATIENCE).await?;
        match (first.protocol, first.opcode) {
            (SECURE_CHANNEL, steps::PBKDF_PARAM_REQUEST) => self.let_in(call, first).await,
            (SECURE_CHANNEL, steps::SIGMA1) => self.meet(call, first).await,
            (INTERACTION, opcode::READ_REQUEST) => {
                let request = Value::from_bytes(&first.body)?;
                let paths = request.get(0).and_then(Value::items).unwrap_or_default();
                self.state.lock().questions.push(paths.len());
                let reports = self.read(&request);
                send_report(&mut call, None, reports, vec![]).await
            }
            (INTERACTION, opcode::SUBSCRIBE_REQUEST) => self.subscribe(call, first).await,
            (INTERACTION, opcode::TIMED_REQUEST) => {
                call.send(INTERACTION, opcode::STATUS_RESPONSE, status_response(0))
                    .await?;
                let command = call.receive(PATIENCE).await?;
                self.obey(call, command, true).await
            }
            (INTERACTION, opcode::INVOKE_REQUEST | opcode::WRITE_REQUEST) => {
                self.obey(call, first, false).await
            }
            other => Err(format!("nobody asks this: {other:?}").into()),
        }
    }

    /// Somebody says that he knows the code.
    async fn let_in(&self, mut call: Exchange, request: Payload) -> TestResult {
        self.state.lock().asked += 1;
        if !self.state.lock().is_waiting {
            return Err("it does not wait for anybody".into());
        }
        let reserved = self.link.reserve()?;
        let parameters = PbkdfParameters {
            iterations: 1000,
            salt: vec![7; 16],
        };
        let knowledge =
            Knowledge::from_passcode(PASSCODE, &parameters.salt, parameters.iterations)?;
        let device = Waiting::new(knowledge.verifier(), parameters, reserved.id());
        let (device, response) = device.on_request(&request.body, Some(QUICK))?;
        call.send(SECURE_CHANNEL, steps::PBKDF_PARAM_RESPONSE, response)
            .await?;
        let (device, pake2) = device.on_pake1(&call.receive(PATIENCE).await?.body)?;
        call.send(SECURE_CHANNEL, steps::PAKE2, pake2).await?;
        let last = call.receive(PATIENCE).await?;
        if last.opcode == STATUS_REPORT {
            // Whoever has called has seen that the code is another one.
            self.state.lock().told = Some(last.body);
            return Ok(());
        }
        let Ok(established) = device.on_pake3(&last.body) else {
            let no = vec![1, 0, 0, 0, 0, 0, 2, 0];
            call.send(SECURE_CHANNEL, STATUS_REPORT, no).await?;
            return Ok(());
        };
        let address = call.address().ok_or("no address")?;
        self.state.lock().challenge = established.keys.attestation_challenge;
        let session = reserved.begin(NewSession {
            keys: established.keys,
            is_initiator: false,
            peer_session: established.peer_session,
            own_node: 0,
            peer_node: 0,
            address,
            timing: QUICK,
        });
        self.state.lock().opened = Some(session.clone());
        self.state.lock().sessions.insert(session.id(), session);
        call.send(SECURE_CHANNEL, STATUS_REPORT, ESTABLISHED.to_vec())
            .await?;
        Ok(())
    }

    /// Another member of the home calls.
    async fn meet(&self, mut call: Exchange, sigma1: Payload) -> TestResult {
        let (member, known) = {
            let state = self.state.lock();
            let member = state.new_member.as_ref().or(state.memory.member.as_ref());
            (member.cloned(), state.memory.resumptions.clone())
        };
        let reserved = self.link.reserve()?;
        let remembers = |id: &[u8; 16]| known.iter().find(|one| one.id == *id).cloned();
        let answer = member
            .ok_or_else(|| "it has no home".into())
            .and_then(|member| {
                let answer = Responder::on_sigma1(&member, reserved.id(), &sigma1.body, remembers)?;
                Ok::<_, TestError>((member, answer))
            });
        let Ok((member, answer)) = answer else {
            let no = vec![1, 0, 0, 0, 0, 0, 1, 0];
            call.send(SECURE_CHANNEL, STATUS_REPORT, no).await?;
            return Ok(());
        };
        let own_node = member.node();
        let address = call.address().ok_or("no address")?;
        let new = |established: &crate::case::Established| NewSession {
            keys: established.keys.clone(),
            is_initiator: false,
            peer_session: established.peer_session,
            own_node,
            peer_node: established.peer.node,
            address,
            timing: QUICK,
        };
        let established = match answer {
            Answer::Resumed(established, sigma2) => {
                let session = reserved.begin(new(&established));
                self.state.lock().sessions.insert(session.id(), session);
                call.send(SECURE_CHANNEL, steps::SIGMA2_RESUME, sigma2)
                    .await?;
                call.receive(PATIENCE).await?;
                self.state.lock().resumed += 1;
                established
            }
            Answer::Full(device, sigma2) => {
                call.send(SECURE_CHANNEL, steps::SIGMA2, sigma2).await?;
                let sigma3 = call.receive(PATIENCE).await?;
                let established = device.on_sigma3(&member, &sigma3.body)?;
                let session = reserved.begin(new(&established));
                {
                    let mut state = self.state.lock();
                    state.sessions.insert(session.id(), session);
                    state.full += 1;
                }
                call.send(SECURE_CHANNEL, STATUS_REPORT, ESTABLISHED.to_vec())
                    .await?;
                established
            }
        };
        let mut state = self.state.lock();
        let node = established.peer.node;
        state.memory.resumptions.retain(|one| one.peer.node != node);
        state.memory.resumptions.push(established.resumption);
        drop(state);
        Ok(())
    }

    fn read(&self, request: &Value) -> Vec<Value> {
        let paths = request
            .get(0)
            .or_else(|| request.get(3))
            .and_then(Value::items)
            .unwrap_or_default();
        let is_asked = |one| paths.iter().any(|path| matches(path, one));
        let attributes = self.state.lock().memory.attributes.clone();
        attributes
            .into_iter()
            .filter(|(one, _)| is_asked(*one))
            .map(|(one, value)| {
                let hidden_by = self.state.lock().memory.hides.get(&one).copied();
                hidden_by.map_or_else(
                    || attribute_report(one, value),
                    |status| hidden(one, status),
                )
            })
            .collect()
    }

    async fn subscribe(&self, mut call: Exchange, request: Payload) -> TestResult {
        let value = Value::from_bytes(&request.body)?;
        let first = value
            .get(5)
            .and_then(Value::items)
            .and_then(|filters| filters.first()?.get(1)?.number::<u64>());
        self.state.lock().wanted = value.get(2).and_then(Value::number).unwrap_or(0);
        // The paths are at another place than in a question.
        let paths = value.get(3).cloned();
        let request = named([(0, paths.unwrap_or(Value::Array(vec![])))]);
        let (reports, events, latest) = {
            let reports = self.read(&request);
            let state = self.state.lock();
            let is_new = |event: &&Value| {
                let number = event.get(1).and_then(Value::number::<u64>);
                number >= first
            };
            let events = state.memory.events.iter().filter(is_new);
            let events: Vec<_> = events.map(|event| named([(1, event.clone())])).collect();
            (reports, events, state.memory.latest)
        };
        if self.has(Habit::Slow) {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        let id = u32::from(rand::random::<u16>()) + 1;
        send_report(&mut call, Some(id), reports, events).await?;
        let session = {
            let mut state = self.state.lock();
            let session = call
                .session_id()
                .and_then(|id| state.sessions.get(&id).cloned())
                .ok_or("no session")?;
            state.subscriptions.clear();
            state.subscriptions.insert(id, session.clone());
            session
        };
        let ends_all = self.has(Habit::EndsAll);
        let answer = named([
            (0, Value::from(id)),
            (2, Value::from(latest)),
            (0xFF, Value::from(11_u8)),
        ]);
        call.send(INTERACTION, opcode::SUBSCRIBE_RESPONSE, answer.to_bytes())
            .await?;
        if ends_all {
            session.close().await;
        }
        Ok(())
    }

    /// Tell everybody who wants to know.
    async fn tell(&self, reports: Vec<Value>, events: Vec<Value>) {
        let all = self.state.lock().subscriptions.clone();
        for (id, session) in all {
            let told = async {
                let mut call = session.exchange()?;
                send_report(&mut call, Some(id), reports.clone(), events.clone()).await
            };
            if told.await.is_err() {
                // Nobody wants to know it any more.
                self.state.lock().subscriptions.remove(&id);
            }
        }
    }

    /// What was there before.
    fn keep(&self, one: Attribute, value: Value) -> Option<Value> {
        self.state.lock().memory.attributes.insert(one, value)
    }

    async fn change(&self, changes: Vec<(Attribute, Value)>) {
        let mut reports = Vec::new();
        for (one, value) in changes {
            let before = self.keep(one, value.clone());
            if before.as_ref() != Some(&value) {
                let hidden_by = self.state.lock().memory.hides.get(&one).copied();
                reports.push(hidden_by.map_or_else(
                    || attribute_report(one, value),
                    |status| hidden(one, status),
                ));
            }
        }
        if !reports.is_empty() {
            self.tell(reports, vec![]).await;
        }
    }

    async fn happens(&self, endpoint: u16, cluster: u32, event: u32, data: Value) {
        let event = {
            let mut state = self.state.lock();
            let number = state.memory.next_event;
            state.memory.next_event += 1;
            let path = Value::list([
                (1, Some(Value::from(endpoint))),
                (2, Some(Value::from(cluster))),
                (3, Some(Value::from(event))),
            ]);
            let event = named([
                (0, path),
                (1, Value::from(number)),
                (2, Value::from(1_u8)),
                (4, Value::from(1_u64)),
                (7, data),
            ]);
            state.memory.events.push(event.clone());
            event
        };
        self.tell(vec![], vec![named([(1, event)])]).await;
    }

    /// Do what a command or a change asks for.
    async fn obey(&self, call: Exchange, request: Payload, is_timed: bool) -> TestResult {
        let value = Value::from_bytes(&request.body)?;
        let one = value
            .get(2)
            .and_then(Value::items)
            .and_then(<[Value]>::first)
            .ok_or("nothing to do")?;
        if request.opcode == opcode::WRITE_REQUEST {
            let path = one.get(1).ok_or("no path")?;
            let number = |name| path.get(name).and_then(Value::number::<u32>);
            let (endpoint, cluster, attribute) = (
                number(2).ok_or("?")?,
                number(3).ok_or("?")?,
                number(4).ok_or("?")?,
            );
            let one_at = at(u16::try_from(endpoint)?, cluster, attribute);
            let new = one.get(2).ok_or("no value")?.clone();
            self.state.lock().written.push((one_at, new.clone()));
            let status = named([(0, path.clone()), (1, success())]);
            let answer = named([(0, Value::Array(vec![status])), (0xFF, Value::from(11_u8))]);
            call.send(INTERACTION, opcode::WRITE_RESPONSE, answer.to_bytes())
                .await?;
            self.change(vec![(one_at, new)]).await;
            return Ok(());
        }
        let path = one.get(0).ok_or("no path")?;
        let number = |name| path.get(name).and_then(Value::number::<u32>);
        let command = Command {
            endpoint: u16::try_from(number(0).ok_or("?")?)?,
            cluster: number(1).ok_or("?")?,
            command: number(2).ok_or("?")?,
        };
        let fields = one.get(1).cloned().unwrap_or(Value::Null);
        self.state.lock().heard.push((command, fields.clone()));
        let name = (command.cluster, command.command);
        let refused = self.state.lock().refuses.get(&name).copied();
        // A door is opened only by a command that was announced.
        let opens = [(0x104, 1), (0x105, 0)].contains(&name) || command.cluster == 0x101;
        let too_slow = opens && !is_timed;
        let has_lost = !self.has(Habit::LosesLastAnswer);
        let is_busy = name == (0x30, 4) && has_lost && self.has(Habit::BusyAfterThat);
        let refused = refused.or_else(|| is_busy.then_some(0x9C));
        let refused = refused.or_else(|| too_slow.then_some(0xC6));
        if name == (0x3E, 4) && self.has(Habit::Slow) {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        if refused == Some(NO_ANSWER) {
            return Ok(());
        }
        let (answer, changes) = match refused {
            Some(status) => (Err(status), vec![]),
            None if command.endpoint == 0 => (self.join(command, &fields)?, vec![]),
            None => (Ok(None), self.effect(command, &fields)),
        };
        let is_lost = |habits: &mut BTreeSet<Habit>| habits.remove(&Habit::LosesLastAnswer);
        if name == (0x30, 4) && is_lost(&mut self.state.lock().memory.habits) {
            return Ok(());
        }
        let inside = match answer {
            Ok(Some((id, fields))) => {
                let path = Value::list([
                    (0, Some(Value::from(command.endpoint))),
                    (1, Some(Value::from(command.cluster))),
                    (2, Some(Value::from(id))),
                ]);
                named([(0, named([(0, path), (1, fields)]))])
            }
            Ok(None) => named([(1, named([(0, path.clone()), (1, success())]))]),
            Err(status) => {
                let status = named([(0, Value::from(status))]);
                named([(1, named([(0, path.clone()), (1, status)]))])
            }
        };
        let answer = named([
            (0, Value::Bool(false)),
            (1, Value::Array(vec![inside])),
            (0xFF, Value::from(11_u8)),
        ]);
        call.send(INTERACTION, opcode::INVOKE_RESPONSE, answer.to_bytes())
            .await?;
        self.change(changes).await;
        Ok(())
    }

    /// What a command changes at a device that does what it is told.
    fn effect(&self, command: Command, fields: &Value) -> Vec<(Attribute, Value)> {
        let endpoint = command.endpoint;
        let field = |name| fields.get(name).cloned().unwrap_or(Value::Null);
        let before = self
            .state
            .lock()
            .memory
            .attributes
            .get(&at(endpoint, 6, 0))
            .cloned();
        let is_on = before == Some(Value::Bool(true));
        let is_now = |cluster, attribute, value| (at(endpoint, cluster, attribute), value);
        match (command.cluster, command.command) {
            (6, 0) => vec![is_now(6, 0, Value::Bool(false))],
            (6, 1) => vec![is_now(6, 0, Value::Bool(true))],
            (6, 2) => vec![is_now(6, 0, Value::Bool(!is_on))],
            (8, 0 | 4) => vec![is_now(8, 0, field(0)), is_now(6, 0, Value::Bool(true))],
            (0x300, 6) => vec![
                is_now(0x300, 0, field(0)),
                is_now(0x300, 1, field(1)),
                is_now(0x300, 8, Value::from(0_u8)),
            ],
            (0x300, 7) => vec![
                is_now(0x300, 3, field(0)),
                is_now(0x300, 4, field(1)),
                is_now(0x300, 8, Value::from(1_u8)),
            ],
            (0x300, 10) => vec![
                is_now(0x300, 7, field(0)),
                is_now(0x300, 8, Value::from(2_u8)),
            ],
            (0x101, 0) => vec![is_now(0x101, 0, Value::from(1_u8))],
            (0x101, 1 | 0x27) => vec![is_now(0x101, 0, Value::from(2_u8))],
            (0x102, 0) => vec![is_now(0x102, 14, Value::from(0_u16))],
            (0x102, 1) => vec![is_now(0x102, 14, Value::from(10_000_u16))],
            (0x102, 5) => vec![is_now(0x102, 14, field(0))],
            (0x102, 8) => vec![is_now(0x102, 15, field(0))],
            _ => vec![],
        }
    }

    /// The commands that make it a member of a home.
    fn join(&self, command: Command, fields: &Value) -> TestResult<Answered> {
        let bytes = |name| fields.get(name).and_then(Value::bytes);
        let said = |code: u8| named([(0, Value::from(code)), (1, Value::from(""))]);
        let (challenge, product) = {
            let state = self.state.lock();
            (state.challenge, state.memory.product.clone())
        };
        Ok(Ok(Some(match (command.cluster, command.command) {
            (0x30, 0) => {
                if fields.get(0).and_then(Value::number) == Some(0_u16) {
                    // Whoever has begun has given up.
                    self.state.lock().give_up();
                }
                (1, said(0))
            }
            (0x30, 2) => (3, said(0)),
            // Nobody is adding it, or not any more (`NoFailSafe`).
            (0x30, 4) if self.state.lock().new_member.is_none() => (5, said(3)),
            (0x30, 4) if self.has(Habit::WantsConsent) => (5, said(6)),
            (0x30, 4) => {
                self.state.lock().stay();
                // The code opens nothing any more.
                let opened = self.state.lock().opened.take();
                if let Some(session) = opened {
                    tokio::spawn(async move { session.close().await });
                }
                self.announce()?;
                self.network.is_gone(Kind::Waiting, &self.waits_as()?);
                (5, said(0))
            }
            (0x3E, 0) => {
                let nonce = bytes(0).ok_or("no nonce")?.try_into()?;
                let (elements, signature) = product.answer(&nonce, &challenge)?;
                let signature = Value::from(&signature[..]);
                (1, named([(0, Value::Bytes(elements)), (1, signature)]))
            }
            (0x3E, 2) => {
                let is_device = fields.get(0).and_then(Value::number) == Some(1_u8);
                let certificate = if is_device {
                    &product.device
                } else {
                    &product.middle
                };
                (3, named([(0, Value::from(&certificate[..]))]))
            }
            (0x3E, 4) => {
                let key = KeyPair::generate();
                let old = self.has(Habit::OldRequest);
                let nonce = if old {
                    &[0; 32]
                } else {
                    bytes(0).ok_or("no nonce")?
                };
                let elements =
                    named([(1, Value::Bytes(request(&key)?)), (2, Value::from(nonce))]).to_bytes();
                self.state.lock().new_key = Some(key);
                let is_wrong = self.has(Habit::SignsForOthers);
                let challenge = if is_wrong { [0; 16] } else { challenge };
                let signature = product.sign(&elements, &challenge)?;
                let signature = Value::from(&signature[..]);
                (5, named([(0, Value::Bytes(elements)), (1, signature)]))
            }
            (0x3E, 0x0B) => {
                self.state.lock().new_root = bytes(0).map(<[u8]>::to_vec);
                return Ok(Ok(None));
            }
            (0x3E, 6) if self.state.lock().memory.has_no_room_for_us.is_some() => {
                let why = self.state.lock().memory.has_no_room_for_us;
                (8, named([(0, Value::from(why.unwrap_or_default()))]))
            }
            (0x3E, 6) => {
                let key = self.state.lock().new_key.take().ok_or("no key")?;
                let root = self.state.lock().new_root.take().ok_or("no root")?;
                let certificate = bytes(0).ok_or("no certificate")?.to_vec();
                let middle = bytes(1).map(<[u8]>::to_vec);
                let epoch = bytes(2).ok_or("no key")?.try_into()?;
                let member = Membership::new(&root, certificate, middle, key, &epoch)?;
                self.announce_member(&member)?;
                self.state.lock().new_member = Some(member);
                (8, named([(0, Value::from(0_u8)), (1, Value::from(1_u8))]))
            }
            (0x3E, 9) => (8, named([(0, Value::from(0_u8))])),
            (0x3E, 0x0A) => {
                let mut state = self.state.lock();
                let status = match fields.get(0).and_then(Value::number) {
                    Some(1_u8) if state.memory.has_other_home => {
                        state.memory.has_other_home = false;
                        0_u8
                    }
                    Some(2) if state.memory.member.is_some() => {
                        state.memory.member = None;
                        state.is_waiting = true;
                        0
                    }
                    _ => 11,
                };
                drop(state);
                self.announce()?;
                (8, named([(0, Value::from(status))]))
            }
            _ => return Ok(Err(0x81)),
        })))
    }
}

/// Ask for a certificate for `key` (PKCS #10).
fn request(key: &KeyPair) -> TestResult<Vec<u8>> {
    let signed = item(
        der::SEQUENCE,
        &[
            &der::integer(&[0]),
            &item(der::SEQUENCE, &[]),
            &der::public_key(key.public().as_bytes()),
            &item(0xA0, &[]),
        ],
    );
    let signature = der::bits(&der::signature(&key.sign(&signed)?));
    Ok(item(
        der::SEQUENCE,
        &[&signed, &der::algorithm(), &signature],
    ))
}

/// Send a report in as many messages as it takes.
async fn send_report(
    call: &mut Exchange,
    id: Option<u32>,
    reports: Vec<Value>,
    events: Vec<Value>,
) -> TestResult {
    let mut parts = vec![(Vec::new(), Vec::new())];
    let mut length = 0;
    let all = reports.into_iter().map(|one| (one, true));
    for (one, is_attribute) in all.chain(events.into_iter().map(|one| (one, false))) {
        let own = one.to_bytes().len();
        length += own;
        if length > LONGEST_REPORT {
            length = own;
            parts.push((Vec::new(), Vec::new()));
        }
        if let Some((attributes, events)) = parts.last_mut() {
            if is_attribute { attributes } else { events }.push(one);
        }
    }
    let last = parts.len() - 1;
    for (number, (attributes, events)) in parts.into_iter().enumerate() {
        let some = |all: Vec<Value>| (!all.is_empty()).then_some(Value::Array(all));
        let has_more = number < last;
        let is_answered = has_more || id.is_some();
        let report = Value::structure([
            (0, id.map(Value::from)),
            (1, some(attributes)),
            (2, some(events)),
            (3, has_more.then_some(Value::Bool(true))),
            (4, (!is_answered).then_some(Value::Bool(true))),
            (0xFF, Some(Value::from(11_u8))),
        ]);
        call.send(INTERACTION, opcode::REPORT_DATA, report.to_bytes())
            .await?;
        if is_answered {
            let answer = call.receive(PATIENCE).await?;
            if status_of(&answer.body)? != 0 {
                return Err("nobody wants to know it".into());
            }
        }
    }
    Ok(())
}
