// SPDX-License-Identifier: Apache-2.0
//! The Linux a home runs on. It is made for [`FLOOR`] or newer (ADR-003) and may
//! run on an older one as well, without a promise (ADR-043). Nothing else in the
//! program asks for the version.

/// The oldest Linux that a home is made for: 7.1.
const FLOOR: (u32, u32) = (7, 1);

/// What there is to say when the system calls itself `release`, `None` if it is
/// new enough or if that is not to be known.
#[must_use]
pub fn remark(release: &str) -> Option<String> {
    let mut numbers = release.trim_end().split(|c: char| !c.is_ascii_digit());
    let mut number = || numbers.next()?.parse::<u32>().ok();
    let version = (number()?, number()?);
    (version < FLOOR).then(|| {
        format!(
            "this computer has Linux {}.{}, and your home is made for Linux {}.{} or newer: it \
             may work all the same, and nobody promises it",
            version.0, version.1, FLOOR.0, FLOOR.1
        )
    })
}

/// What the system of this computer calls itself, `7.3.4+deb14-arm64` for
/// example (proc(5), `/proc/sys/kernel/osrelease`).
#[must_use]
pub fn release() -> String {
    std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::remark;

    #[test]
    fn an_older_linux_is_named_with_what_it_means() {
        for (release, version) in [
            ("6.1.0-41-amd64\n", "6.1"),
            ("6.12.47+rpt-rpi-v8", "6.12"),
            ("6.18.44", "6.18"),
            ("7.0.0-1004-azure", "7.0"),
            ("7.0-rc3", "7.0"),
            ("5.15", "5.15"),
        ] {
            let expected = format!(
                "this computer has Linux {version}, and your home is made for Linux 7.1 or newer: \
                 it may work all the same, and nobody promises it"
            );
            assert_eq!(remark(release), Some(expected), "{release}");
        }
    }

    #[test]
    fn a_new_one_is_no_line() {
        for release in [
            "7.1.0",
            "7.1-rc1",
            "7.3.4+deb14-arm64\n",
            "7.10.1",
            "8.0.0",
            "10.0",
        ] {
            assert_eq!(remark(release), None, "{release}");
        }
    }

    /// Nothing is said that is a guess.
    #[test]
    fn a_name_that_says_nothing_is_no_line() {
        for release in [
            "",
            "\n",
            "6",
            "six.one",
            "-6.1",
            "6.x",
            "99999999999.1",
            ".",
        ] {
            assert_eq!(remark(release), None, "{release:?}");
        }
    }
}
