// SPDX-License-Identifier: Apache-2.0
//! The moments and lengths of time somebody writes into a request.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lengths_have_a_unit() {
        assert_eq!(length("30s"), Some(30));
        assert_eq!(length("1h30m"), Some(5400));
        assert_eq!(length("2 days"), Some(172_800));
        for text in ["", "5", "m", "5 years", "-5m", "99999999999999999999s", "ü"] {
            assert_eq!(length(text), None, "{text}");
        }
    }

    #[test]
    fn a_moment_is_a_number_a_length_or_a_date() {
        assert_eq!(moment("1700000000", 5), Some(1_700_000_000));
        assert_eq!(moment("10m", 1000), Some(1600));
        assert_eq!(moment("2023-11-14T23:13:20+01:00", 5), Some(1_700_000_000));
        assert_eq!(moment("tomorrow", 5), None);
        assert_eq!(moment("1969-01-01T00:00:00Z", 5), None);
    }
}
