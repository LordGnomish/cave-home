// SPDX-License-Identifier: Apache-2.0
//! The sentences, in three languages. They are our own.
//!
//! `<what>` stands for a thing or a kind of things in all the ways the language
//! has to say it, `<here>` for a room, `<few>` for "a bit". The words `percent`
//! and `degrees` are also what the signs for them are read as.

use super::kinds::kind_in;
use super::tokens::number_in;
use crate::label::Lang;
use crate::template::{Template, TemplateError};
use std::sync::LazyLock;

/// What somebody wants a thing to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    On,
    Off,
    Open,
    Close,
    /// Up and down are the ways of a blind; for an awning they say nothing.
    Up,
    Down,
    /// Out and in are the ways of an awning.
    Out,
    In,
    Stop,
    Lock,
    Unlock,
    /// So bright, or so far open.
    Level,
    Brighter,
    Darker,
    Degrees,
    Warmer,
    Colder,
}

/// What somebody wants to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Question {
    On,
    Off,
    Open,
    Closed,
    Locked,
    Unlocked,
    /// How warm it is.
    Warm,
}

/// What a sentence means. Where the language has one word for several things,
/// "aç" for a lamp and for a curtain, the thing says which of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Meaning {
    Do(&'static [Act]),
    Tell(&'static [Question]),
}

/// One sentence.
#[derive(Debug)]
pub struct Sentence {
    pub meaning: Meaning,
    pub template: Template,
}

type Said = (Meaning, &'static [&'static str]);

struct Grammar {
    what: &'static [&'static str],
    here: &'static str,
    few: &'static str,
    said: &'static [Said],
}

use Meaning::{Do, Tell};

const ENGLISH: Grammar = Grammar {
    what: &[
        "[(the|my|our)] {thing} [(in|of|at|on) [the] {room}]",
        "[the] {thing} {kind}",
        "[{all}] [(the|my|our)] {kind} [(in|of|at|on) [the] {room}]",
        "[{all}] [(the|my|our)] {room} {kind}",
    ],
    here: "[(in|at)] [the] {room}",
    few: "[(a bit|a little|a little bit)]",
    said: &[
        (
            Do(&[Act::On]),
            &[
                "(turn|switch) on <what>",
                "(turn|switch) <what> on",
                "<what> on",
            ],
        ),
        (
            Do(&[Act::Off]),
            &[
                "(turn|switch) off <what>",
                "(turn|switch) <what> off",
                "<what> off",
            ],
        ),
        (Do(&[Act::Open]), &["open [up] <what>"]),
        (Do(&[Act::Close]), &["(close|shut) <what>"]),
        (
            Do(&[Act::Up]),
            &[
                "(raise|lift|pull up|roll up) <what>",
                "(put|pull|roll|move) <what> up",
                "<what> up",
            ],
        ),
        (
            Do(&[Act::Down]),
            &[
                "(lower|pull down|roll down) <what>",
                "(put|pull|roll|move) <what> down",
                "<what> down",
            ],
        ),
        (
            Do(&[Act::Out]),
            &[
                "extend <what>",
                "(put|roll|wind|pull|move) out <what>",
                "(put|roll|wind|pull|move) <what> out",
                "<what> out",
            ],
        ),
        (
            Do(&[Act::In]),
            &[
                "retract <what>",
                "(put|roll|wind|pull|bring|take|move) in <what>",
                "(put|roll|wind|pull|bring|take|move) <what> in",
                "<what> in",
            ],
        ),
        (Do(&[Act::Stop]), &["stop <what>"]),
        (Do(&[Act::Lock]), &["lock [up] <what>", "lock <what> up"]),
        (Do(&[Act::Unlock]), &["unlock <what>"]),
        (
            Do(&[Act::Level]),
            &[
                "[(set|dim|turn|put|bring|open|move)] <what> [(to|at)] {level} percent",
                "set the brightness of <what> to {level} percent",
                "(set|dim) <what> to {level}",
            ],
        ),
        (
            Do(&[Act::Brighter]),
            &[
                "[make] <what> <few> brighter",
                "brighten [up] <what>",
                "[make it] <few> brighter [<here>]",
                "[make] <here> <few> brighter",
            ],
        ),
        (
            Do(&[Act::Darker]),
            &[
                "[make] <what> <few> (darker|dimmer)",
                "dim <what>",
                "[make it] <few> (darker|dimmer) [<here>]",
                "[make] <here> <few> (darker|dimmer)",
            ],
        ),
        (
            Do(&[Act::Warmer, Act::Brighter]),
            &["turn up <what>", "turn <what> up"],
        ),
        (
            Do(&[Act::Colder, Act::Darker]),
            &["turn down <what>", "turn <what> down"],
        ),
        (
            Do(&[Act::Degrees]),
            &[
                "[(set|turn|make|heat|put|bring)] <what> [(to|at)] {level} degrees",
                "[(set|turn|make|heat|put|bring)] <here> [(to|at)] {level} degrees",
                "set the temperature <here> to {level} [degrees]",
                "set the {room} temperature to {level} [degrees]",
                "set the temperature of [the] {room} to {level} [degrees]",
            ],
        ),
        (
            Do(&[Act::Warmer]),
            &[
                "[make] <here> <few> warmer",
                "[make it] <few> warmer [<here>]",
                "[make] <what> <few> warmer",
                "(warm|heat) up <here>",
            ],
        ),
        (
            Do(&[Act::Colder]),
            &[
                "[make] <here> <few> (colder|cooler)",
                "[make it] <few> (colder|cooler) [<here>]",
                "[make] <what> <few> (colder|cooler)",
                "cool down <here>",
            ],
        ),
        (
            Tell(&[Question::On]),
            &["(is|are) <what> on", "<what> (is|are) on"],
        ),
        (
            Tell(&[Question::Off]),
            &["(is|are) <what> off", "<what> (is|are) off"],
        ),
        (
            Tell(&[Question::Open]),
            &["(is|are) <what> open", "<what> (is|are) open"],
        ),
        (
            Tell(&[Question::Closed]),
            &[
                "(is|are) <what> (closed|shut)",
                "<what> (is|are) (closed|shut)",
            ],
        ),
        (
            Tell(&[Question::Locked]),
            &["(is|are) <what> locked", "<what> (is|are) locked"],
        ),
        (
            Tell(&[Question::Unlocked]),
            &["(is|are) <what> unlocked", "<what> (is|are) unlocked"],
        ),
        (
            Tell(&[Question::Warm]),
            &[
                "how (warm|cold|hot|cool) is [it] <here>",
                "(what is|whats) the temperature <here>",
                "(what is|whats) the temperature of [the] {room}",
                "(what is|whats) the {room} temperature",
            ],
        ),
    ],
};

const GERMAN: Grammar = Grammar {
    what: &[
        "[(der|die|das|den|dem|unser|unsere)] {thing} [(in|im|in der|in den|ins|am|an der|auf dem|auf der|vom|von der|zum) {room}]",
        "(in|im|in der|am|an der|auf dem|auf der) {room} [(der|die|das|den|dem)] {thing}",
        "[(der|die|das|den|dem)] {thing} {kind}",
        "[{all}] [(der|die|das|den|dem|unser|unsere)] {kind} [(in|im|in der|in den|ins|am|an der|auf dem|auf der|vom|von der|zum) {room}]",
        "(in|im|in der|am|an der|auf dem|auf der) {room} [{all}] [(der|die|das|den|dem)] {kind}",
        "[{all}] [(der|die|das|den|dem)] {room} {kind}",
    ],
    here: "[(in|im|in der|am|an der|auf dem|auf der)] [(der|die|das|den)] {room}",
    few: "[(etwas|ein bisschen|ein wenig|bisschen)]",
    said: &[
        (
            Do(&[Act::On]),
            &[
                "(schalte|schalt|mach|mache|dreh|drehe) <what> (an|ein)",
                "<what> (an|anschalten|einschalten|anmachen)",
            ],
        ),
        // "Markise ein" and "Markise aus" are the ways of an awning.
        (Do(&[Act::On, Act::In]), &["<what> ein"]),
        (Do(&[Act::Off, Act::Out]), &["<what> aus"]),
        (
            Do(&[Act::Off]),
            &[
                "(schalte|schalt|mach|mache|dreh|drehe) <what> aus",
                "<what> (ausschalten|ausmachen)",
            ],
        ),
        (
            Do(&[Act::Open]),
            &[
                "(öffne|öffnen) <what>",
                "<what> (öffnen|aufmachen|auf)",
                "(mach|mache) <what> auf",
            ],
        ),
        (
            Do(&[Act::Close]),
            &[
                "(schließe|schließ|schliesse|schliess) <what>",
                "<what> (schließen|schliessen|zumachen|zu)",
                "(mach|mache) <what> zu",
            ],
        ),
        (
            Do(&[Act::Up]),
            &[
                "(fahr|fahre|zieh|ziehe|mach|mache|lass|lasse) <what> (hoch|rauf|nach oben)",
                "<what> (hoch|rauf|hochfahren|nach oben)",
            ],
        ),
        (
            Do(&[Act::Down]),
            &[
                "(fahr|fahre|zieh|ziehe|mach|mache|lass|lasse) <what> (runter|herunter|nach unten)",
                "<what> (runter|herunter|runterfahren|herunterfahren|nach unten)",
            ],
        ),
        (
            Do(&[Act::Out]),
            &[
                "(fahr|fahre|roll|rolle|kurbel|kurble|mach|mache) <what> (raus|heraus)",
                "(fahr|fahre|roll|rolle) <what> aus",
                "<what> (raus|ausfahren|rausfahren)",
            ],
        ),
        (
            Do(&[Act::In]),
            &[
                "(fahr|fahre|roll|rolle|kurbel|kurble|hol|hole|mach|mache) <what> (rein|herein)",
                "(fahr|fahre|roll|rolle|hol|hole) <what> ein",
                "<what> (rein|einfahren|reinfahren|einholen|reinholen)",
            ],
        ),
        (
            Do(&[Act::Stop]),
            &[
                "(stopp|stoppe|stoppen) <what>",
                "<what> (stopp|stoppen|anhalten)",
                "(halt|halte) <what> an",
            ],
        ),
        (
            Do(&[Act::Lock]),
            &[
                "(schließe|schließ|schliesse|schliess|sperr|sperre) <what> (ab|zu)",
                "(verriegle|verriegele|verriegel) <what>",
                "<what> (abschließen|verriegeln|absperren|zusperren)",
            ],
        ),
        (
            Do(&[Act::Unlock]),
            &[
                "(schließe|schließ|schliesse|schliess|sperr|sperre) <what> auf",
                "(entriegle|entriegele|entriegel) <what>",
                "<what> (aufschließen|entriegeln|aufsperren)",
            ],
        ),
        (
            Do(&[Act::Level]),
            &[
                "[(stelle|stell|setze|setz|dimme|dimm|mach|mache|fahr|fahre|öffne)] <what> [auf] {level} (prozent|percent)",
                "(dimme|dimm) <what> auf {level}",
            ],
        ),
        (
            Do(&[Act::Brighter]),
            &[
                "[(mach|mache)] <what> <few> heller",
                "[(mach|mache)] [es] <here> <few> heller",
                "[(mach|mache)] [es] <few> heller",
            ],
        ),
        (
            Do(&[Act::Darker]),
            &[
                "[(mach|mache)] <what> <few> dunkler",
                "[(mach|mache)] [es] <here> <few> dunkler",
                "[(mach|mache)] [es] <few> dunkler",
                "(dimme|dimm) <what>",
            ],
        ),
        (
            Do(&[Act::Degrees]),
            &[
                "[(stelle|stell|setze|setz|mach|mache|heize|heiz|dreh|drehe)] <what> [auf] {level} (grad|degrees) [celsius]",
                "[(stelle|stell|setze|setz|mach|mache|heize|heiz)] [es] <here> [auf] {level} (grad|degrees) [celsius]",
                "(stelle|stell|setze|setz) die temperatur <here> auf {level} [(grad|degrees)]",
            ],
        ),
        (
            Do(&[Act::Warmer]),
            &[
                "[(mach|mache)] [es] <here> <few> wärmer",
                "[(mach|mache)] [es] <few> wärmer [<here>]",
                "[(mach|mache)] <what> <few> wärmer",
                "(dreh|drehe|stell|stelle) <what> (auf|hoch|höher)",
            ],
        ),
        (
            Do(&[Act::Colder]),
            &[
                "[(mach|mache)] [es] <here> <few> (kälter|kühler)",
                "[(mach|mache)] [es] <few> (kälter|kühler) [<here>]",
                "[(mach|mache)] <what> <few> (kälter|kühler)",
                "(dreh|drehe|stell|stelle) <what> (runter|herunter|niedriger|zurück)",
            ],
        ),
        (
            Tell(&[Question::On]),
            &[
                "(ist|sind) <what> (an|eingeschaltet|angeschaltet)",
                "<what> (ist|sind) (an|eingeschaltet)",
            ],
        ),
        (
            Tell(&[Question::Off]),
            &[
                "(ist|sind) <what> (aus|ausgeschaltet)",
                "<what> (ist|sind) (aus|ausgeschaltet)",
            ],
        ),
        (
            Tell(&[Question::Open]),
            &[
                "(ist|sind) <what> (offen|auf|geöffnet)",
                "<what> (ist|sind) (offen|auf|geöffnet)",
            ],
        ),
        (
            Tell(&[Question::Closed]),
            &[
                "(ist|sind) <what> (zu|geschlossen)",
                "<what> (ist|sind) (zu|geschlossen)",
            ],
        ),
        (
            Tell(&[Question::Locked]),
            &[
                "(ist|sind) <what> (abgeschlossen|verriegelt|abgesperrt|zugesperrt)",
                "<what> (ist|sind) (abgeschlossen|verriegelt)",
            ],
        ),
        (
            Tell(&[Question::Unlocked]),
            &[
                "(ist|sind) <what> (aufgeschlossen|entriegelt|unverschlossen)",
                "<what> (ist|sind) (aufgeschlossen|entriegelt|unverschlossen)",
            ],
        ),
        (
            Tell(&[Question::Warm]),
            &[
                "wie (warm|kalt|heiß|kühl) ist es <here>",
                "wie ist die temperatur <here>",
                "wie viel grad (hat|sind|ist) es <here>",
                "[die] temperatur <here>",
            ],
        ),
    ],
};

const TURKISH: Grammar = Grammar {
    what: &[
        "[{room}] {thing}",
        "{thing} {kind}",
        "[{room}] [{all}] {kind}",
        "{all} {room} {kind}",
    ],
    here: "{room}",
    few: "[(daha|biraz|biraz daha)]",
    said: &[
        // One word for a lamp, a curtain and a lock.
        (
            Do(&[Act::On, Act::Unlock, Act::Open]),
            &["<what> (aç|açar mısın|açın|açılsın)"],
        ),
        (
            Do(&[Act::Off, Act::Close]),
            &["<what> (kapat|kapa|kapatır mısın|kapatın|kapansın)"],
        ),
        (
            Do(&[Act::On]),
            &["<what> (yak|yakar mısın|yansın|çalıştır)"],
        ),
        (Do(&[Act::Off]), &["<what> (söndür|söndürür müsün|sönsün)"]),
        (
            Do(&[Act::Up]),
            &["<what> (kaldır|yukarı kaldır|yukarı çek)"],
        ),
        (Do(&[Act::Down]), &["<what> (indir|aşağı indir)"]),
        (Do(&[Act::Out]), &["<what> (ger|uzat|dışarı çıkar)"]),
        (
            Do(&[Act::In]),
            &["<what> (topla|içeri al|içeri çek|geri çek)"],
        ),
        (Do(&[Act::Stop]), &["<what> durdur"]),
        (
            Do(&[Act::Lock]),
            &["<what> (kilitle|kilitler misin|kilitlensin)"],
        ),
        (
            Do(&[Act::Level]),
            &[
                "<what> [parlaklığını] (yüzde|percent) {level} [(yap|ayarla|olsun|getir|aç)]",
                "<what> {level} percent [(yap|ayarla|olsun|getir|aç)]",
            ],
        ),
        (
            Do(&[Act::Brighter]),
            &[
                "<what> <few> (parlak yap|parlaklaştır|aydınlat)",
                "<what> parlaklığını <few> (artır|arttır|yükselt)",
                "<here> <few> aydınlat",
            ],
        ),
        (
            Do(&[Act::Darker]),
            &[
                "<what> <few> (loş yap|loşlaştır|karart)",
                "<what> parlaklığını <few> (azalt|düşür|kıs)",
            ],
        ),
        (Do(&[Act::Darker, Act::Colder]), &["<what> <few> kıs"]),
        (
            Do(&[Act::Degrees]),
            &[
                "<what> {level} (derece|dereceye|degrees) [(yap|ayarla|olsun|getir)]",
                "<here> [sıcaklığını] {level} (derece|dereceye|degrees) [(yap|ayarla|olsun|getir)]",
            ],
        ),
        (
            Do(&[Act::Warmer]),
            &[
                "<here> <few> (ısıt|sıcak yap|sıcak olsun|ısınsın)",
                "<here> sıcaklığını <few> (artır|arttır|yükselt)",
                "<what> <few> (artır|arttır|yükselt)",
            ],
        ),
        (
            Do(&[Act::Colder]),
            &[
                "<here> <few> (serinlet|soğut|serin yap|serin olsun)",
                "<here> sıcaklığını <few> (azalt|düşür)",
                "<what> <few> (azalt|düşür)",
            ],
        ),
        (Tell(&[Question::On, Question::Open]), &["<what> açık [mı]"]),
        (
            Tell(&[Question::Off, Question::Closed]),
            &["<what> kapalı [mı]"],
        ),
        (Tell(&[Question::On]), &["<what> (yanıyor|çalışıyor) mu"]),
        (Tell(&[Question::Locked]), &["<what> kilitli [mi]"]),
        (
            Tell(&[Question::Warm]),
            &[
                "<here> [(şu an|şimdi)] kaç derece",
                "<here> ne kadar (sıcak|soğuk)",
                "<here> sıcaklığı [(kaç|nedir|ne kadar|kaç derece)]",
            ],
        ),
    ],
};

/// The sentences of `lang`.
pub fn sentences(lang: Lang) -> &'static [Sentence] {
    static EN: LazyLock<Vec<Sentence>> = LazyLock::new(|| compiled(&ENGLISH));
    static DE: LazyLock<Vec<Sentence>> = LazyLock::new(|| compiled(&GERMAN));
    static TR: LazyLock<Vec<Sentence>> = LazyLock::new(|| compiled(&TURKISH));
    match lang {
        Lang::En => &EN,
        Lang::De => &DE,
        Lang::Tr => &TR,
    }
}

/// A sentence with a slip in it is left out; a test says that there is none.
fn compiled(grammar: &Grammar) -> Vec<Sentence> {
    read(grammar).filter_map(Result::ok).collect()
}

fn read(grammar: &Grammar) -> impl Iterator<Item = Result<Sentence, TemplateError>> + '_ {
    grammar.said.iter().flat_map(move |(meaning, said)| {
        said.iter().flat_map(move |said| {
            let said = said
                .replace("<here>", grammar.here)
                .replace("<few>", grammar.few);
            // One for each way to say what, or the one that does not say it.
            let whats = if said.contains("<what>") {
                grammar.what
            } else {
                &[""]
            };
            whats.iter().map(move |what| {
                let template = Template::parse(&said.replace("<what>", what))?;
                Ok(Sentence {
                    meaning: *meaning,
                    template,
                })
            })
        })
    })
}

/// Whether `said` can stand in the place `slot`, as far as the language goes.
pub fn suits(slot: &str, said: &str, lang: Lang) -> bool {
    match slot {
        "all" => is_all(said, lang),
        "level" => number_in(said, lang).is_some(),
        "kind" => kind_in(said, lang).is_some(),
        _ => false,
    }
}

/// Whether `said` means all of them: also "which", because the answer to that is
/// about each.
fn is_all(said: &str, lang: Lang) -> bool {
    let words: &[&str] = match lang {
        Lang::En => &[
            "all", "all of", "every", "each", "any", "any of", "which", "what",
        ],
        Lang::De => &[
            "alle",
            "allen",
            "sämtliche",
            "jede",
            "jedes",
            "jeden",
            "welche",
            "welches",
            "irgendwelche",
        ],
        Lang::Tr => &["bütün", "tüm", "her", "hangi"],
    };
    words.contains(&said)
}

/// What somebody says before what they want, or behind it.
pub const fn asks_nicely(lang: Lang) -> &'static [&'static [&'static str]] {
    match lang {
        Lang::En => &[
            &["can", "you"],
            &["could", "you"],
            &["would", "you"],
            &["will", "you"],
        ],
        Lang::De => &[&["kannst", "du"], &["könntest", "du"], &["würdest", "du"]],
        Lang::Tr => &[],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_is_no_slip_in_a_sentence() -> Result<(), TemplateError> {
        for grammar in [&ENGLISH, &GERMAN, &TURKISH] {
            for sentence in read(grammar) {
                let slots = sentence?.template.slot_names();
                let known = ["thing", "room", "kind", "all", "level"];
                for slot in slots {
                    assert!(known.contains(&slot.as_str()), "{slot}");
                }
            }
        }
        Ok(())
    }
}
