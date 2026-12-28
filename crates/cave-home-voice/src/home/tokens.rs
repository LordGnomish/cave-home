// SPDX-License-Identifier: Apache-2.0
//! A wish as the words in it, and a name in the forms it takes in a sentence.

use crate::label::Lang;
use crate::number_words::parse_number;
use std::collections::BTreeSet;

/// The token for "%", in every language.
pub const PERCENT: &str = "percent";
/// The token for "°", in every language.
pub const DEGREES: &str = "degrees";

/// What is polite and changes nothing.
const POLITE: &[&str] = &[
    "please", "bitte", "mal", "lütfen", "danke", "thanks", "acaba",
];

/// Small letters as `lang` has them: the capital of the Turkish `ı` is `I`, and
/// that of its `i` is `İ`.
fn small(word: &str, lang: Lang) -> String {
    let mut small = String::with_capacity(word.len());
    for letter in word.chars() {
        match letter {
            'I' if lang == Lang::Tr => small.push('ı'),
            'İ' => small.push('i'),
            _ => small.extend(letter.to_lowercase()),
        }
    }
    small
}

/// The words of `text`, without what is polite.
///
/// A number stays the one it is: "22.5" is neither 22 nor 225, and "-5" not 5.
pub fn tokens(text: &str, lang: Lang) -> Vec<String> {
    let words = all_tokens(text, lang).into_iter();
    words
        .filter(|word| !POLITE.contains(&word.as_str()))
        .collect()
}

fn all_tokens(text: &str, lang: Lang) -> Vec<String> {
    let text = text.replace('%', &format!(" {PERCENT} "));
    let text = text.replace("°C", "°").replace("°c", "°");
    let text = text.replace('°', &format!(" {DEGREES} "));
    text.split_whitespace()
        .filter_map(|word| {
            let word = number(word).unwrap_or_else(|| {
                let word: String = word.chars().filter(|c| c.is_alphanumeric()).collect();
                small(&word, lang)
            });
            (!word.is_empty()).then_some(word)
        })
        .collect()
}

/// `word` if it is a number in digits, with a point for the comma and without
/// the ending behind a Turkish apostrophe ("22'ye").
fn number(word: &str) -> Option<String> {
    let word = word.split(['\'', '’']).next()?;
    let word = word.trim_end_matches(['.', ',', '!', '?', ';', ':']);
    let digits = word.strip_prefix('-').unwrap_or(word);
    let is_number = digits.starts_with(|c: char| c.is_ascii_digit())
        && digits
            .chars()
            .all(|c| c.is_ascii_digit() || c == '.' || c == ',');
    is_number.then(|| word.replace(',', "."))
}

/// The number that `said` is, in digits or in words.
pub fn number_in(said: &str, lang: Lang) -> Option<f64> {
    if said.starts_with(|c: char| c.is_ascii_digit() || c == '-') {
        return said.parse().ok();
    }
    let whole = parse_number(said, lang).or_else(|| {
        // "yirmiye", "elliye", "kırka"
        let endings = ["ye", "ya", "e", "a"].into_iter();
        (lang == Lang::Tr)
            .then(|| endings.filter_map(|ending| said.strip_suffix(ending)))?
            .find_map(|said| parse_number(said, lang))
    });
    whole.map(f64::from)
}

/// A name in every form in which a sentence of `lang` can have it.
///
/// More forms than a person would say do no harm: they are only compared with
/// what somebody has said.
pub fn forms(name: &str, lang: Lang) -> BTreeSet<String> {
    let mut forms = BTreeSet::new();
    // A Turkish home can have a lamp with an English name, in capitals.
    for spelling in [lang, Lang::En] {
        let name = all_tokens(name, spelling).join(" ");
        if name.is_empty() {
            continue;
        }
        if lang == Lang::Tr {
            forms.extend(turkish(&name));
        }
        forms.insert(name);
    }
    forms
}

/// `noun` with the endings of the cases, for one that ends as "kapı" does and
/// for one that ends as "yatak odası" does.
pub fn turkish(noun: &str) -> BTreeSet<String> {
    let mut forms = BTreeSet::from([noun.to_owned()]);
    let Some(last) = noun.chars().last() else {
        return forms;
    };
    let vowel = noun.chars().rev().find(|c| is_vowel(*c)).unwrap_or('e');
    // The two harmonies: four vowels, and two.
    let narrow = match vowel {
        'a' | 'ı' => 'ı',
        'o' | 'u' => 'u',
        'ö' | 'ü' => 'ü',
        _ => 'i',
    };
    let wide = if matches!(vowel, 'a' | 'ı' | 'o' | 'u') {
        'a'
    } else {
        'e'
    };
    let mut add = |form: String| forms.insert(form);
    if is_vowel(last) {
        add(format!("{noun}y{narrow}"));
        add(format!("{noun}y{wide}"));
        add(format!("{noun}n{narrow}n"));
        // "odası" is somebody's, and has an n of its own.
        add(format!("{noun}n{narrow}"));
        add(format!("{noun}n{wide}"));
        for between in ["", "n"] {
            add(format!("{noun}{between}d{wide}"));
            add(format!("{noun}{between}d{wide}ki"));
        }
        return forms;
    }
    let hard = if "fstkçşhp".contains(last) {
        't'
    } else {
        'd'
    };
    add(format!("{noun}{hard}{wide}"));
    add(format!("{noun}{hard}{wide}ki"));
    for stem in stems(noun) {
        add(format!("{stem}{narrow}"));
        add(format!("{stem}{narrow}n"));
        add(format!("{stem}{wide}"));
    }
    forms
}

/// `noun` before an ending with a vowel: "mutfak" and "mutfağ".
pub fn stems(noun: &str) -> Vec<String> {
    let mut stems = vec![noun.to_owned()];
    for (hard, soft) in [('k', 'ğ'), ('p', 'b'), ('ç', 'c'), ('t', 'd')] {
        if let Some(stem) = noun.strip_suffix(hard) {
            stems.push(format!("{stem}{soft}"));
        }
    }
    stems
}

const fn is_vowel(letter: char) -> bool {
    matches!(letter, 'a' | 'e' | 'ı' | 'i' | 'o' | 'ö' | 'u' | 'ü')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_stays_the_one_it_is() {
        let said = |text| tokens(text, Lang::En).join(" ");
        assert_eq!(said("set it to 22.5 °C."), "set it to 22.5 degrees");
        assert_eq!(said("22,5 degrees"), "22.5 degrees");
        assert_eq!(said("to -5 degrees"), "to -5 degrees");
        assert_eq!(said("to 50%!"), "to 50 percent");
        assert_eq!(tokens("%50'ye", Lang::Tr), ["percent", "50"]);
        assert_eq!(number_in("22.5", Lang::En), Some(22.5));
        assert_eq!(number_in("-5", Lang::En), Some(-5.0));
        assert_eq!(number_in("1.2.3", Lang::En), None);
        assert_eq!(number_in("yirmi ikiye", Lang::Tr), Some(22.0));
        assert_eq!(number_in("elli", Lang::Tr), Some(50.0));
        assert_eq!(number_in("ellie", Lang::En), None);
    }

    #[test]
    fn capitals_are_those_of_the_language() {
        assert_eq!(tokens("IŞIĞI AÇ, lütfen!", Lang::Tr).join(" "), "ışığı aç");
        assert_eq!(tokens("İyi", Lang::Tr), ["iyi"]);
        assert_eq!(tokens("LIGHT", Lang::En), ["light"]);
        // A name from elsewhere, written in either way.
        assert!(forms("IKEA", Lang::Tr).contains("ikea"));
        assert!(forms("IKEA", Lang::Tr).contains("ıkea"));
        assert!(forms("  ", Lang::Tr).is_empty());
    }

    #[test]
    fn a_turkish_name_has_its_endings() {
        for (name, said) in [
            ("Mutfak", "mutfağı mutfakta mutfaktaki mutfağın mutfağa"),
            ("Banyo", "banyoyu banyoda banyodaki banyonun banyoya"),
            ("Ön kapı", "ön_kapıyı ön_kapının"),
            ("Tente", "tenteyi tentenin"),
            ("Salon", "salonu salonda salondaki salonun"),
            (
                "Yatak odası",
                "yatak_odasını yatak_odasındaki yatak_odasının",
            ),
        ] {
            let forms = forms(name, Lang::Tr);
            for form in said.split(' ') {
                let form = form.replace('_', " ");
                assert!(forms.contains(&form), "{form} of {name}: {forms:?}");
            }
        }
    }
}
