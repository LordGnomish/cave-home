// SPDX-License-Identifier: Apache-2.0
//! Why a motor has not done what it was asked, in words for a family.
//!
//! The box says a number, a word or both (`FailureType` in
//! `enums/general.py` of `pyoverkiz`, MIT, release 1.20.3).

/// What a failure means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// Somebody has wanted something else in the meantime.
    Overtaken,
    /// It cannot, for this reason.
    Because(String),
}

struct Reason {
    /// What is in the word.
    words: &'static [&'static str],
    numbers: &'static [i64],
    sentence: &'static str,
}

/// The first one counts.
const REASONS: [Reason; 13] = [
    Reason {
        words: &["HAZARD"],
        numbers: &[153, 161],
        sentence: "something is in its way",
    },
    Reason {
        words: &["PRIORITY_LOCK__WIND", "PRIORITY_LOCK_WIND"],
        numbers: &[176, 190, 191],
        sentence: "its protection against wind holds it",
    },
    Reason {
        words: &["PRIORITY_LOCK__RAIN", "PRIORITY_LOCK_RAIN"],
        numbers: &[169],
        sentence: "its protection against rain holds it",
    },
    Reason {
        words: &["DEAD_SENSOR"],
        numbers: &[158, 193],
        sentence: "its wind or sun sensor does not answer, so it stays where it is safe",
    },
    Reason {
        words: &["PRIORITY_LOCK", "LOCKED"],
        numbers: &[
            167, 168, 170, 171, 172, 173, 174, 175, 177, 178, 182, 192, 194,
        ],
        sentence: "it is locked: a switch at the wall or a safety device goes first",
    },
    Reason {
        words: &["OVERHEATING"],
        numbers: &[154, 162],
        sentence: "its motor is too warm and needs a rest",
    },
    Reason {
        words: &["DOOR_IS_OPENED"],
        numbers: &[156, 164],
        sentence: "a door is open",
    },
    Reason {
        words: &["MAINTENANCE"],
        numbers: &[157, 159, 165, 410, 430],
        sentence: "it needs somebody to look after it",
    },
    Reason {
        words: &["BATTERY"],
        numbers: &[402, 422],
        sentence: "its battery is too low",
    },
    Reason {
        words: &["MANUALLY_CONTROLLED", "NOREMOTECONTROL", "MODELOCALENABLED"],
        numbers: &[107, 110, 400, 420],
        sentence: "it can only be moved by hand at the moment",
    },
    Reason {
        words: &["DEVICE_LIMITATION"],
        numbers: &[155, 163],
        sentence: "it cannot go further than this",
    },
    Reason {
        words: &["USER_ACTION_NEEDED"],
        numbers: &[407, 427],
        sentence: "somebody has to do something at the device itself",
    },
    Reason {
        words: &[
            "NOANSWER",
            "NO_ANSWER",
            "PEER_DOWN",
            "TIMED_OUT",
            "TIME_OUT",
        ],
        numbers: &[102, 10_001, 10_005, 20_001, 20_002, 20_003, 60_004],
        sentence: "it does not answer the box: is it without power, or too far away?",
    },
];

const OVERTAKEN: Reason = Reason {
    words: &["CANCELLED", "COMMAND_INTERRUPTED"],
    numbers: &[106, 185, 10_002],
    sentence: "",
};

impl Reason {
    fn is_it(&self, code: Option<i64>, word: &str) -> bool {
        if word.is_empty() {
            code.is_some_and(|code| self.numbers.contains(&code))
        } else {
            self.words.iter().any(|one| word.contains(one))
        }
    }
}

impl Failure {
    /// What the number `code` and the `word` mean. The word goes first: it is
    /// what the motor says, where the number is what the box makes of it.
    pub fn of(code: Option<i64>, word: &str) -> Self {
        let word = word.trim().to_uppercase();
        let by_number = |reason: &&Reason| reason.is_it(code, "");
        let by_word = |reason: &&Reason| !word.is_empty() && reason.is_it(None, &word);
        let find = |is_it: &dyn Fn(&&Reason) -> bool| {
            if is_it(&&OVERTAKEN) {
                return Some(Self::Overtaken);
            }
            let reason = REASONS.iter().find(is_it)?;
            Some(Self::Because(reason.sentence.to_owned()))
        };
        find(&by_word)
            .or_else(|| find(&by_number))
            .unwrap_or_else(|| {
                let named: String = word
                    .chars()
                    .filter(|letter| !letter.is_control())
                    .take(80)
                    .collect();
                Self::Because(match (named.is_empty(), code) {
                    (false, _) => format!("the box says `{named}`"),
                    (true, Some(code)) => format!("the box says number {code}"),
                    (true, None) => "the box does not say why".to_owned(),
                })
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_failure_is_a_sentence() {
        for (code, word, expected) in [
            (
                Some(12),
                "NONEXEC_BLOCKED_BY_HAZARD",
                "something is in its way",
            ),
            (Some(161), "", "something is in its way"),
            (Some(176), "", "its protection against wind holds it"),
            (
                None,
                "priority_lock__wind",
                "its protection against wind holds it",
            ),
            (
                None,
                "PRIORITY_LOCK__RAIN",
                "its protection against rain holds it",
            ),
            (
                Some(167),
                "",
                "it is locked: a switch at the wall or a safety device goes first",
            ),
            (
                None,
                "PRIORITY_LOCK__LOCAL_USER",
                "it is locked: a switch at the wall or a safety device goes first",
            ),
            (None, "WHILEEXEC_BATTERY_LEVEL", "its battery is too low"),
            // The word says nothing, and the number does.
            (Some(153), "SOMETHING", "something is in its way"),
            (Some(9), "SOME\nTHING", "the box says `SOMETHING`"),
            (Some(9), "", "the box says number 9"),
            (None, "", "the box does not say why"),
        ] {
            let expected = Failure::Because(expected.to_owned());
            assert_eq!(Failure::of(code, word), expected, "{code:?} {word}");
        }
        for (code, word) in [(Some(106), ""), (None, "CMDCANCELLED"), (Some(185), "")] {
            assert_eq!(Failure::of(code, word), Failure::Overtaken);
        }
    }

    /// No number has two reasons.
    #[test]
    fn a_number_means_one_thing() {
        let mut all: Vec<i64> = REASONS
            .iter()
            .chain([&OVERTAKEN])
            .flat_map(|reason| reason.numbers)
            .copied()
            .collect();
        let count = all.len();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), count);
    }
}
