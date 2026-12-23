// SPDX-License-Identifier: Apache-2.0
//! The name that was meant by a misspelt one, as the reader of rules in
//! cave-home-automation finds it.

/// Longer words are not compared: no name here is nearly as long.
const LONGEST: usize = 60;

/// The one of `names` that looks most like `word`, the first of several, or
/// `None` if none looks alike.
///
/// Capital letters, spaces and dashes cost nothing. A letter too much, too few
/// or wrong costs one, and so do two neighbours in the wrong order; how much a
/// word may cost depends on its length.
pub fn nearest<'n>(word: &str, names: impl IntoIterator<Item = &'n str>) -> Option<&'n str> {
    let word = letters(word);
    let most = match word.len() {
        0..=2 => 0,
        3..=4 => 1,
        5..=8 => 2,
        _ if word.len() > LONGEST => return None,
        _ => 3,
    };
    names
        .into_iter()
        .map(|name| (distance(&word, &letters(name)), name))
        .filter(|(distance, _)| *distance <= most)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, name)| name)
}

fn letters(word: &str) -> Vec<char> {
    let letters = word.chars().take(LONGEST + 1);
    letters
        .map(|c| match c {
            ' ' | '-' => '_',
            other => other.to_ascii_lowercase(),
        })
        .collect()
}

/// How many slips lie between `word` and `name` (the edit distance with swaps
/// of neighbours, "optimal string alignment").
fn distance(word: &[char], name: &[char]) -> usize {
    // The rows for the last two letters of `word`, and the one that is made.
    let mut before_last: Vec<usize> = Vec::new();
    let mut last: Vec<usize> = (0..=name.len()).collect();
    for (i, letter) in word.iter().enumerate() {
        let mut row = Vec::with_capacity(last.len());
        row.push(i + 1);
        for (j, other) in name.iter().enumerate() {
            let replaced = last[j] + usize::from(letter != other);
            let mut best = replaced.min(last[j + 1] + 1).min(row[j] + 1);
            let swapped = i > 0 && j > 0 && word[i - 1] == *other && name[j - 1] == *letter;
            if swapped {
                best = best.min(before_last[j - 1] + 1);
            }
            row.push(best);
        }
        before_last = std::mem::replace(&mut last, row);
    }
    last.last().copied().unwrap_or(usize::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&str; 6] = ["host", "latitude", "time_zone", "Lamps.yaml", "mqtt", "id"];

    #[test]
    fn small_slips_find_the_name_and_other_words_find_nothing() {
        for (word, expected) in [
            ("hots", Some("host")),
            ("Host", Some("host")),
            ("lattitude", Some("latitude")),
            ("time zone", Some("time_zone")),
            ("timezone", Some("time_zone")),
            ("lamp.yaml", Some("Lamps.yaml")),
            ("mqt", Some("mqtt")),
            ("", None),
            ("ip", None),
            ("brightness", None),
            (&"d".repeat(4000), None),
        ] {
            assert_eq!(nearest(word, NAMES), expected, "{word}");
        }
    }
}
