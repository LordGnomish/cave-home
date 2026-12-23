// SPDX-License-Identifier: Apache-2.0
//! What a person reads about the bridge, in the languages of the home
//! (ADR-007, `docs/ui-language.md`).

/// A language of the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    English,
    German,
    Turkish,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::English, Self::German, Self::Turkish];

    /// The one of the three texts that is in this language.
    pub(super) const fn of(self, [english, german, turkish]: [&'static str; 3]) -> &'static str {
        match self {
            Self::English => english,
            Self::German => german,
            Self::Turkish => turkish,
        }
    }
}
