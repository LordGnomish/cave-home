//! Pins for the four playback toggles: `random`, `repeat`, `single`, `consume`.
//!
//! The toggles reach a client as four lines of the MPD `status` reply and come
//! from a client as the request lines `random 0|1`, `repeat 0|1`, `single 0|1`
//! and `consume 0|1`. In between they decide which song follows the one that
//! just finished. The tables below record all of that for every combination of
//! the four toggles (sixteen, in the order `all_toggles` yields them).
//!
//! `modes_of` and `toggles_of` are the only places in this file that build a
//! `Modes` value directly or read one apart.

use cave_home_audio_mopidy::{
    Command, Mode, Modes, NextSong, ParseError, Playback, Tracklist, parse, status,
};

type Fallible<T> = Result<T, Box<dyn std::error::Error>>;
type TestResult = Fallible<()>;

/// The four toggles in the order `random`, `repeat`, `single`, `consume`.
type Toggles = [bool; 4];

/// The shuffle seed of the tables. With it a three-song queue plays in the
/// order 2, 0, 1.
const SEED: u64 = 42;

/// The toggle set with exactly the given toggles on, built directly.
const fn modes_of(on: Toggles) -> Modes {
    let [random, repeat, single, consume] = on;
    let mut modes = Modes::new();
    modes.set(Mode::Random, random);
    modes.set(Mode::Repeat, repeat);
    modes.set(Mode::Single, single);
    modes.set(Mode::Consume, consume);
    modes
}

/// The four toggles of a set, read back.
const fn toggles_of(modes: Modes) -> Toggles {
    [
        modes.is_on(Mode::Random),
        modes.is_on(Mode::Repeat),
        modes.is_on(Mode::Single),
        modes.is_on(Mode::Consume),
    ]
}

/// Every combination of the four toggles: the last toggle alternates fastest,
/// and off comes before on.
fn all_toggles() -> Vec<Toggles> {
    let mut all = Vec::new();
    for random in [false, true] {
        for repeat in [false, true] {
            for single in [false, true] {
                for consume in [false, true] {
                    all.push([random, repeat, single, consume]);
                }
            }
        }
    }
    all
}

/// The combination as it is written at the start of a table line.
fn label(on: Toggles) -> String {
    let [random, repeat, single, consume] = on.map(u8::from);
    format!("random={random} repeat={repeat} single={single} consume={consume}")
}

/// Switches one toggle of a player through its setter; `index` counts in the
/// order `random`, `repeat`, `single`, `consume`.
fn set_toggle(player: &mut Playback, index: usize, on: bool) -> TestResult {
    match index {
        0 => player.set_random(on),
        1 => player.set_repeat(on),
        2 => player.set_single(on),
        3 => player.set_consume(on),
        other => return Err(format!("no toggle {other}").into()),
    }
    Ok(())
}

/// A stopped player whose toggles were set through the four setters.
fn player_with(on: Toggles) -> Fallible<Playback> {
    let mut player = Playback::new();
    for (index, value) in on.into_iter().enumerate() {
        set_toggle(&mut player, index, value)?;
    }
    Ok(player)
}

/// Applies a toggle request line to a player, as the engine does once the
/// line is parsed.
fn apply_line(player: &mut Playback, line: &str) -> TestResult {
    match parse(line)? {
        Command::Random(on) => player.set_random(on),
        Command::Repeat(on) => player.set_repeat(on),
        Command::Single(on) => player.set_single(on),
        Command::Consume(on) => player.set_consume(on),
        other => return Err(format!("not a toggle command: {other:?}").into()),
    }
    Ok(())
}

/// The queue `a`, `b`, `c`.
fn queue() -> Tracklist {
    let mut queue = Tracklist::new();
    for uri in ["a", "b", "c"] {
        queue.add(uri, None, None);
    }
    queue
}

/// Compiles only for a plain value type with a default: copyable, comparable,
/// printable and free to cross threads.
const fn assert_value_type<T: Copy + Eq + Default + std::fmt::Debug + Send + Sync + 'static>() {}

/// Compares one rendered line per toggle combination with `expected`.
fn assert_table(expected: &[&str; 16], observe: impl Fn(Toggles) -> String) {
    let combinations = all_toggles();
    assert_eq!(combinations.len(), expected.len());
    for (on, want) in combinations.into_iter().zip(expected) {
        let line = format!("{} | {}", label(on), observe(on));
        assert_eq!(&line, want);
    }
}

/// The `status` reply of a stopped player with an empty queue.
const STATUS: [(&str, &str); 16] = [
    (
        "random=0 repeat=0 single=0 consume=0",
        "volume: 50\nrepeat: 0\nrandom: 0\nsingle: 0\nconsume: 0\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=0 repeat=0 single=0 consume=1",
        "volume: 50\nrepeat: 0\nrandom: 0\nsingle: 0\nconsume: 1\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=0 repeat=0 single=1 consume=0",
        "volume: 50\nrepeat: 0\nrandom: 0\nsingle: 1\nconsume: 0\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=0 repeat=0 single=1 consume=1",
        "volume: 50\nrepeat: 0\nrandom: 0\nsingle: 1\nconsume: 1\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=0 repeat=1 single=0 consume=0",
        "volume: 50\nrepeat: 1\nrandom: 0\nsingle: 0\nconsume: 0\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=0 repeat=1 single=0 consume=1",
        "volume: 50\nrepeat: 1\nrandom: 0\nsingle: 0\nconsume: 1\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=0 repeat=1 single=1 consume=0",
        "volume: 50\nrepeat: 1\nrandom: 0\nsingle: 1\nconsume: 0\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=0 repeat=1 single=1 consume=1",
        "volume: 50\nrepeat: 1\nrandom: 0\nsingle: 1\nconsume: 1\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=1 repeat=0 single=0 consume=0",
        "volume: 50\nrepeat: 0\nrandom: 1\nsingle: 0\nconsume: 0\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=1 repeat=0 single=0 consume=1",
        "volume: 50\nrepeat: 0\nrandom: 1\nsingle: 0\nconsume: 1\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=1 repeat=0 single=1 consume=0",
        "volume: 50\nrepeat: 0\nrandom: 1\nsingle: 1\nconsume: 0\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=1 repeat=0 single=1 consume=1",
        "volume: 50\nrepeat: 0\nrandom: 1\nsingle: 1\nconsume: 1\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=1 repeat=1 single=0 consume=0",
        "volume: 50\nrepeat: 1\nrandom: 1\nsingle: 0\nconsume: 0\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=1 repeat=1 single=0 consume=1",
        "volume: 50\nrepeat: 1\nrandom: 1\nsingle: 0\nconsume: 1\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=1 repeat=1 single=1 consume=0",
        "volume: 50\nrepeat: 1\nrandom: 1\nsingle: 1\nconsume: 0\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
    (
        "random=1 repeat=1 single=1 consume=1",
        "volume: 50\nrepeat: 1\nrandom: 1\nsingle: 1\nconsume: 1\nplaylistlength: 0\nstate: stop\nOK\n",
    ),
];

/// `next_after` on the queue `a`, `b`, `c` once position 0, 1, 2 and 5 (past
/// the end) has finished, with the shuffle seed `SEED`.
const NEXT_AFTER: [&str; 16] = [
    "random=0 repeat=0 single=0 consume=0 | Play(1) Play(2) Stop Play(0)",
    "random=0 repeat=0 single=0 consume=1 | Play(1) Play(2) Stop Play(0)",
    "random=0 repeat=0 single=1 consume=0 | Stop Stop Stop Stop",
    "random=0 repeat=0 single=1 consume=1 | Stop Stop Stop Stop",
    "random=0 repeat=1 single=0 consume=0 | Play(1) Play(2) Play(0) Play(0)",
    "random=0 repeat=1 single=0 consume=1 | Play(1) Play(2) Play(0) Play(0)",
    "random=0 repeat=1 single=1 consume=0 | Play(0) Play(1) Play(2) Play(2)",
    "random=0 repeat=1 single=1 consume=1 | Play(0) Play(1) Play(2) Play(2)",
    "random=1 repeat=0 single=0 consume=0 | Play(1) Stop Play(0) Play(2)",
    "random=1 repeat=0 single=0 consume=1 | Play(1) Stop Play(0) Play(2)",
    "random=1 repeat=0 single=1 consume=0 | Stop Stop Stop Stop",
    "random=1 repeat=0 single=1 consume=1 | Stop Stop Stop Stop",
    "random=1 repeat=1 single=0 consume=0 | Play(1) Play(2) Play(0) Play(2)",
    "random=1 repeat=1 single=0 consume=1 | Play(1) Play(2) Play(0) Play(2)",
    "random=1 repeat=1 single=1 consume=0 | Play(0) Play(1) Play(2) Play(2)",
    "random=1 repeat=1 single=1 consume=1 | Play(0) Play(1) Play(2) Play(2)",
];

/// `consume_finished` on a fresh queue `a`, `b`, `c` once position 0, 1, 2 and
/// 3 (past the end) has finished: what it returns and the songs left.
///
/// As the code stands, `single` and `random` do not change these outcomes.
const CONSUME_FINISHED: [&str; 16] = [
    "random=0 repeat=0 single=0 consume=0 | Stop abc | Stop abc | Stop abc | Stop abc",
    "random=0 repeat=0 single=0 consume=1 | Play(0) bc | Play(1) ac | Stop ab | Stop abc",
    "random=0 repeat=0 single=1 consume=0 | Stop abc | Stop abc | Stop abc | Stop abc",
    "random=0 repeat=0 single=1 consume=1 | Play(0) bc | Play(1) ac | Stop ab | Stop abc",
    "random=0 repeat=1 single=0 consume=0 | Stop abc | Stop abc | Stop abc | Stop abc",
    "random=0 repeat=1 single=0 consume=1 | Play(0) bc | Play(1) ac | Play(0) ab | Stop abc",
    "random=0 repeat=1 single=1 consume=0 | Stop abc | Stop abc | Stop abc | Stop abc",
    "random=0 repeat=1 single=1 consume=1 | Play(0) bc | Play(1) ac | Play(0) ab | Stop abc",
    "random=1 repeat=0 single=0 consume=0 | Stop abc | Stop abc | Stop abc | Stop abc",
    "random=1 repeat=0 single=0 consume=1 | Play(0) bc | Play(1) ac | Stop ab | Stop abc",
    "random=1 repeat=0 single=1 consume=0 | Stop abc | Stop abc | Stop abc | Stop abc",
    "random=1 repeat=0 single=1 consume=1 | Play(0) bc | Play(1) ac | Stop ab | Stop abc",
    "random=1 repeat=1 single=0 consume=0 | Stop abc | Stop abc | Stop abc | Stop abc",
    "random=1 repeat=1 single=0 consume=1 | Play(0) bc | Play(1) ac | Play(0) ab | Stop abc",
    "random=1 repeat=1 single=1 consume=0 | Stop abc | Stop abc | Stop abc | Stop abc",
    "random=1 repeat=1 single=1 consume=1 | Play(0) bc | Play(1) ac | Play(0) ab | Stop abc",
];

#[test]
fn status_reply_for_every_toggle_combination() -> TestResult {
    let combinations = all_toggles();
    assert_eq!(combinations.len(), STATUS.len());
    for (on, (line_label, reply)) in combinations.into_iter().zip(STATUS) {
        assert_eq!(label(on), line_label);
        assert_eq!(status(&player_with(on)?, &Tracklist::new()), reply);
    }
    // A new player has every toggle off.
    let (_, all_off) = STATUS[0];
    assert_eq!(status(&Playback::new(), &Tracklist::new()), all_off);
    Ok(())
}

#[test]
fn toggle_request_lines_lead_to_the_same_status_reply() -> TestResult {
    for (on, (_, reply)) in all_toggles().into_iter().zip(STATUS) {
        let [random, repeat, single, consume] = on.map(u8::from);
        let mut player = Playback::new();
        for line in [
            format!("random {random}"),
            format!("repeat {repeat}"),
            format!("single {single}"),
            format!("consume {consume}"),
        ] {
            apply_line(&mut player, &line)?;
        }
        assert_eq!(status(&player, &Tracklist::new()), reply);
        assert_eq!(player, player_with(on)?);
    }
    Ok(())
}

#[test]
fn toggle_request_lines_parse_to_their_commands() {
    assert_eq!(parse("random 0"), Ok(Command::Random(false)));
    assert_eq!(parse("random 1"), Ok(Command::Random(true)));
    assert_eq!(parse("repeat 0"), Ok(Command::Repeat(false)));
    assert_eq!(parse("repeat 1"), Ok(Command::Repeat(true)));
    assert_eq!(parse("single 0"), Ok(Command::Single(false)));
    assert_eq!(parse("single 1"), Ok(Command::Single(true)));
    assert_eq!(parse("consume 0"), Ok(Command::Consume(false)));
    assert_eq!(parse("consume 1"), Ok(Command::Consume(true)));
}

#[test]
fn toggle_request_lines_with_another_value_are_refused() {
    for name in ["random", "repeat", "single", "consume"] {
        assert_eq!(
            parse(name).map_err(|error| error.to_string()),
            Err(format!("missing argument: {name}"))
        );
        for value in ["2", "-1", "01", "on", "true", "oneshot"] {
            let refused = parse(&format!("{name} {value}"));
            assert_eq!(
                refused,
                Err(ParseError::BadArgument {
                    arg: name,
                    value: value.to_owned()
                })
            );
            assert_eq!(
                refused.map_err(|error| error.to_string()),
                Err(format!("bad value for {name}: {value}"))
            );
        }
    }
}

#[test]
fn playing_status_reply_keeps_the_toggle_lines_in_place() -> TestResult {
    let mut player = player_with([false, true, false, true])?;
    player.set_volume(60)?;
    player.play_at(1);
    player.set_elapsed(12.5)?;
    assert_eq!(
        status(&player, &queue()),
        "volume: 60\nrepeat: 1\nrandom: 0\nsingle: 0\nconsume: 1\nplaylistlength: 3\n\
         state: play\nsong: 1\nsongid: 1\nelapsed: 12.500\nOK\n"
    );
    Ok(())
}

#[test]
fn a_toggle_set_holds_exactly_the_toggles_it_was_built_with() -> TestResult {
    assert_eq!(toggles_of(Modes::default()), [false; 4]);
    assert_eq!(Modes::default(), modes_of([false; 4]));
    assert_eq!(Playback::new().modes(), Modes::default());
    for on in all_toggles() {
        assert_eq!(toggles_of(modes_of(on)), on, "{}", label(on));
        assert_eq!(player_with(on)?.modes(), modes_of(on), "{}", label(on));
        assert_eq!(toggles_of(player_with(on)?.modes()), on, "{}", label(on));
    }
    Ok(())
}

#[test]
fn a_toggle_set_is_a_plain_copyable_value() {
    assert_value_type::<Modes>();
    let original = modes_of([true, false, true, false]);
    let copy = original;
    assert_eq!(original, copy);
}

#[test]
fn toggle_sets_are_equal_only_for_equal_toggles() {
    for left in all_toggles() {
        for right in all_toggles() {
            assert_eq!(
                modes_of(left) == modes_of(right),
                left == right,
                "{} and {}",
                label(left),
                label(right)
            );
        }
    }
}

#[test]
fn each_setter_switches_its_own_toggle_and_no_other() -> TestResult {
    for before in all_toggles() {
        for index in 0..before.len() {
            for value in [false, true] {
                let mut player = player_with(before)?;
                set_toggle(&mut player, index, value)?;
                let mut after = before;
                after[index] = value;
                assert_eq!(
                    toggles_of(player.modes()),
                    after,
                    "toggle {index} to {value} from {}",
                    label(before)
                );
                assert_eq!(player, player_with(after)?);
            }
        }
    }
    Ok(())
}

#[test]
fn next_song_for_every_toggle_combination() {
    let queue = queue();
    assert_eq!(queue.shuffle_order(SEED), [2, 0, 1]);
    assert_table(&NEXT_AFTER, |on| {
        let next = |current| queue.next_after(current, modes_of(on), SEED);
        format!("{:?} {:?} {:?} {:?}", next(0), next(1), next(2), next(5))
    });
}

#[test]
fn next_song_on_an_empty_queue_is_stop_for_every_toggle_combination() {
    let empty = Tracklist::new();
    for on in all_toggles() {
        assert_eq!(
            empty.next_after(0, modes_of(on), SEED),
            NextSong::Stop,
            "{}",
            label(on)
        );
    }
}

#[test]
fn consumed_song_for_every_toggle_combination() {
    assert_table(&CONSUME_FINISHED, |on| {
        let finished = |current| {
            let mut queue = queue();
            let next = queue.consume_finished(current, modes_of(on));
            let left: String = queue.songs().iter().map(|song| song.uri.as_str()).collect();
            format!("{next:?} {left}")
        };
        format!(
            "{} | {} | {} | {}",
            finished(0),
            finished(1),
            finished(2),
            finished(3)
        )
    });
}

#[test]
fn consuming_the_only_song_stops_for_every_toggle_combination() {
    for on in all_toggles() {
        let mut queue = Tracklist::new();
        queue.add("a", None, None);
        let [_, _, _, consume] = on;
        assert_eq!(
            queue.consume_finished(0, modes_of(on)),
            NextSong::Stop,
            "{}",
            label(on)
        );
        assert_eq!(queue.is_empty(), consume, "{}", label(on));
    }
}

#[test]
fn debug_text_lists_the_four_toggles_by_name() -> TestResult {
    for on in all_toggles() {
        let [random, repeat, single, consume] = on;
        assert_eq!(
            format!("{:?}", modes_of(on)),
            format!(
                "Modes {{ random: {random}, repeat: {repeat}, single: {single}, \
                 consume: {consume} }}"
            )
        );
    }
    assert_eq!(
        format!("{:?}", Modes::default()),
        "Modes { random: false, repeat: false, single: false, consume: false }"
    );
    assert_eq!(
        format!("{:#?}", modes_of([false, true, false, true])),
        "Modes {\n    random: false,\n    repeat: true,\n    single: false,\n    consume: true,\n}"
    );
    assert_eq!(
        format!("{:?}", player_with([true, false, true, false])?),
        "Playback { state: Stop, volume: 50, current: None, elapsed: 0.0, \
         modes: Modes { random: true, repeat: false, single: true, consume: false } }"
    );
    Ok(())
}
