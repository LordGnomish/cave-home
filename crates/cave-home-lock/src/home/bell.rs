// SPDX-License-Identifier: Apache-2.0
//! When somebody rings. An Opener says only when somebody has rung last.

use time::OffsetDateTime;

/// The last ring that an Opener has told of since it is there.
#[derive(Debug, Default)]
pub struct Bell(Option<OffsetDateTime>);

impl Bell {
    /// Somebody has rung last at `rung`. Returns whether that is news: the first
    /// word of it can be from last week, and it can be told twice and in any
    /// order.
    pub fn is_told(&mut self, rung: OffsetDateTime) -> bool {
        let Some(before) = self.0 else {
            self.0 = Some(rung);
            return false;
        };
        self.0 = Some(before.max(rung));
        before < rung
    }

    /// Nobody hears it any more.
    pub const fn is_lost(&mut self) {
        self.0 = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use time::Duration;
    use time::macros::datetime;

    #[test]
    fn only_a_later_ring_is_news() {
        let first = datetime!(2026-12-23 18:00 UTC);
        let later = first + Duration::MINUTE;
        let mut bell = Bell::default();
        assert!(!bell.is_told(first), "it was found like that");
        assert!(!bell.is_told(first));
        assert!(bell.is_told(later));
        for old in [first, later] {
            assert!(!bell.is_told(old), "{old}");
        }
        bell.is_lost();
        assert!(
            !bell.is_told(later + Duration::MINUTE),
            "nobody has heard it"
        );
    }
}
