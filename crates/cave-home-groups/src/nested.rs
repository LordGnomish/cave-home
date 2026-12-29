// SPDX-License-Identifier: Apache-2.0
//! Groups in groups: how many there are in one another, and whether one is in
//! itself.

use std::collections::{BTreeMap, BTreeSet};

/// How many groups can be in one another.
///
/// What changes in the innermost one is found out in each of them, one after the
/// other in the same turn. No household comes near this end.
pub const MOST: usize = 20;

/// What is in which group, by their ids.
#[derive(Debug, Default)]
pub struct Nested(BTreeMap<String, Vec<String>>);

/// How many groups are in one another in a group, as far as that is known.
#[derive(Debug)]
struct Count {
    depth: usize,
    /// So many of the groups in it are still to be counted.
    left: usize,
}

impl Nested {
    /// The group `id` with these `members`, unless it is there already.
    pub fn add(&mut self, id: String, members: Vec<String>) {
        self.0.entry(id).or_insert(members);
    }

    /// The group `id` has these `members` from now on.
    pub fn set(&mut self, id: &str, members: Vec<String>) {
        self.0.insert(id.to_owned(), members);
    }

    /// How many groups are in one another in each group, itself counted. That of
    /// one that is in itself has no end, and neither has that of one around it:
    /// they are not there.
    pub fn depths(&self) -> BTreeMap<&str, usize> {
        let mut counts = BTreeMap::new();
        let mut around: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for (id, members) in &self.0 {
            let inner = members.iter().filter_map(|id| self.0.get_key_value(id));
            let inner: BTreeSet<&str> = inner.map(|(id, _)| id.as_str()).collect();
            let left = inner.len();
            counts.insert(id.as_str(), Count { depth: 1, left });
            for one in inner {
                around.entry(one).or_default().push(id);
            }
        }
        let innermost = counts.iter().filter(|(_, count)| count.left == 0);
        let mut next: Vec<(&str, usize)> = innermost.map(|(id, _)| (*id, 1)).collect();
        while let Some((id, depth)) = next.pop() {
            for outer in around.get(id).into_iter().flatten() {
                if let Some(count) = counts.get_mut(outer) {
                    count.depth = count.depth.max(depth + 1);
                    count.left -= 1;
                    if count.left == 0 {
                        next.push((outer, count.depth));
                    }
                }
            }
        }
        let ended = counts.into_iter().filter(|(_, count)| count.left == 0);
        ended.map(|(id, count)| (id, count.depth)).collect()
    }

    /// Whether the group `id` is in itself, perhaps through others.
    pub fn is_in_itself(&self, id: &str) -> bool {
        let mut seen = BTreeSet::new();
        let mut next = vec![id];
        while let Some(group) = next.pop() {
            for member in self.0.get(group).into_iter().flatten() {
                if member == id {
                    return true;
                }
                if seen.insert(member) {
                    next.push(member);
                }
            }
        }
        false
    }

    /// Those that are in themselves.
    pub fn circles(&self) -> Vec<&str> {
        let depths = self.depths();
        let ids = self.0.keys().map(String::as_str);
        // Only one without an end can be.
        ids.filter(|id| !depths.contains_key(id) && self.is_in_itself(id))
            .collect()
    }

    /// The first group in each row that is one too many.
    pub fn first_too_many(&self) -> Vec<String> {
        let depths = self.depths().into_iter();
        let first = depths.filter(|(_, depth)| *depth == MOST + 1);
        first.map(|(id, _)| id.to_owned()).collect()
    }

    /// Those that a home does not have: one that is in itself would change for
    /// ever, and too many in one another take too long. The log says which.
    pub fn left_out(mut self) -> Vec<String> {
        let mut out: Vec<String> = self.circles().into_iter().map(str::to_owned).collect();
        for id in &out {
            tracing::error!(
                target: "cave_home_groups",
                "`{id}` is in itself, perhaps through another group, and is left out"
            );
            self.0.remove(id);
        }
        for id in self.first_too_many() {
            tracing::error!(
                target: "cave_home_groups",
                "`{id}` is left out, and every group that it is in: a home takes {MOST} groups \
                 in one another at most"
            );
        }
        let depths = self.depths().into_iter();
        out.extend(
            depths
                .filter(|(_, depth)| *depth > MOST)
                .map(|(id, _)| id.to_owned()),
        );
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nested(groups: &[(&str, &[&str])]) -> Nested {
        let mut nested = Nested::default();
        for (id, members) in groups {
            let members = members.iter().map(|&member| member.to_owned()).collect();
            nested.add((*id).to_owned(), members);
        }
        nested
    }

    #[test]
    fn the_longest_way_in_counts() {
        let nested = nested(&[
            ("a", &["lamp"]),
            ("b", &["a", "lamp", "a"]),
            ("c", &["a", "b"]),
            ("d", &["c", "a"]),
            ("other", &[]),
        ]);
        let depths = nested.depths();
        let expected = [("a", 1), ("b", 2), ("c", 3), ("d", 4), ("other", 1)];
        assert_eq!(depths, BTreeMap::from(expected));
        assert_eq!(nested.circles(), [""; 0]);
    }

    #[test]
    fn a_circle_has_no_end_and_neither_has_what_is_around_it() {
        let nested = nested(&[
            ("a", &["b"]),
            ("b", &["a", "in"]),
            ("in", &["lamp"]),
            ("itself", &["itself"]),
            ("around", &["a"]),
        ]);
        assert_eq!(nested.depths(), BTreeMap::from([("in", 1)]));
        assert_eq!(nested.circles(), ["a", "b", "itself"]);
        assert!(!nested.is_in_itself("around"));
        assert_eq!(nested.left_out(), ["a", "b", "itself"]);
    }
}
