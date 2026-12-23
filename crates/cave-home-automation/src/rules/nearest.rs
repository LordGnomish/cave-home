// SPDX-License-Identifier: Apache-2.0
//! The name that was meant by a misspelt one.

/// Longer words are not compared: no name here is nearly as long.
const LONGEST: usize = 40;

/// The one of `names` that looks most like `word`, the first of several, or
/// `None` if none looks alike.
///
/// Upper case, spaces and dashes count as small slips that cost nothing. A
/// letter too much, too few or wrong costs one, and so do two neighbours in
/// the wrong order; how much a word may cost depends on its length. The
/// first half of a name (`entity` for `entity_id`) costs one as well.
pub(super) fn nearest(
    word: &str,
    names: impl IntoIterator<Item = &'static str>,
) -> Option<&'static str> {
    let word: Vec<char> = word
        .chars()
        .take(LONGEST + 1)
        .map(|c| match c {
            ' ' | '-' => '_',
            other => other.to_ascii_lowercase(),
        })
        .collect();
    let most = match word.len() {
        0..=2 => 0,
        3..=4 => 1,
        5..=8 => 2,
        _ if word.len() > LONGEST => return None,
        _ => 3,
    };
    names
        .into_iter()
        .map(|name| (distance(&word, name), name))
        .filter(|(distance, _)| *distance <= most)
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, name)| name)
}

/// How many slips lie between `word` and `name` (the edit distance with
/// swaps of neighbours, "optimal string alignment").
fn distance(word: &[char], name: &str) -> usize {
    let name: Vec<char> = name.chars().collect();
    if word.len() >= 3 && name.starts_with(word) && name.get(word.len()) == Some(&'_') {
        return 1;
    }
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

    const NAMES: [&str; 6] = ["triggers", "entity_id", "from", "for", "data", "if"];

    #[test]
    fn small_slips_find_the_name() {
        for (word, name) in [
            ("trigers", "triggers"),
            ("trigggers", "triggers"),
            ("Triggers", "triggers"),
            ("tirggers", "triggers"),
            ("entity-id", "entity_id"),
            ("entity id", "entity_id"),
            ("entity", "entity_id"),
            ("form", "from"),
            ("dta", "data"),
        ] {
            assert_eq!(nearest(word, NAMES), Some(name), "{word}");
        }
    }

    #[test]
    fn other_words_find_nothing() {
        for word in [
            "",
            "i",
            "ig",
            "xyz",
            "brightness",
            "lamps",
            &"d".repeat(4000),
        ] {
            assert_eq!(nearest(word, NAMES), None, "{word}");
        }
    }

    #[test]
    fn a_name_is_nearest_to_itself() {
        for name in NAMES.into_iter().filter(|name| name.len() > 2) {
            assert_eq!(nearest(name, NAMES), Some(name));
        }
    }
}
