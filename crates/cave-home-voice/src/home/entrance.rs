// SPDX-License-Identifier: Apache-2.0
//! Names that say that people come in there.

use super::tokens::tokens;
use crate::label::Lang;

/// Whether `name` has the word for a garage, a gate or a door in it, in any of the
/// languages: a family does not name everything in the one it speaks to the home.
pub fn is_named_so(name: &str) -> bool {
    // Turkish for the capitals of "KAPI", the others for those of "GATE IN".
    [Lang::En, Lang::Tr]
        .into_iter()
        .flat_map(|lang| tokens(name, lang))
        .any(|word| is_word_for_it(&word))
}

fn is_word_for_it(word: &str) -> bool {
    let plain = [
        "gate", "gates", "door", "doors", "tore", "tür", "türe", "türen",
    ];
    let ends = ["frontdoor", "backdoor", "sidedoor", "tür", "tuer", "türe"];
    // "Hoftor", and neither "Motor" nor "Ventilator".
    let gate = word
        .strip_suffix("tor")
        .is_some_and(|first| !first.ends_with(['a', 'i', 'k', 'o', 'u']));
    let is_other = ["kültür", "miniatür"].contains(&word);
    let is_one = plain.contains(&word)
        || gate
        || word.contains("garag")
        || word.contains("garaj")
        || word.starts_with("kapı")
        || ends.iter().any(|end| word.ends_with(end));
    is_one && !is_other
}
