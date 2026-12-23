// SPDX-License-Identifier: Apache-2.0
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fingerprint_is_read_as_it_is_written_and_as_a_browser_shows_it() {
        let found = Fingerprint::of(&[1, 2, 3]);
        let written = found.to_string();
        assert_eq!(written.len(), 64);
        assert_eq!(written.parse(), Ok(found));
        let mut shown = String::new();
        for (place, digit) in written.to_uppercase().char_indices() {
            if place > 0 && place % 2 == 0 {
                shown.push(':');
            }
            shown.push(digit);
        }
        assert_eq!(shown.parse(), Ok(found));
        for text in ["", "01", &"+1".repeat(32), &"0".repeat(63), &"0".repeat(65)] {
            assert_eq!(text.parse::<Fingerprint>(), Err(NoFingerprint), "{text}");
        }
    }

    /// Whoever shows a certificate without having its key is not remembered in
    /// the place of the console.
    #[test]
    fn a_certificate_is_remembered_when_its_owner_has_shown_the_key() -> Result<(), Error> {
        let certificate = ConsoleCertificate::first();
        let shown = CertificateDer::from(vec![1, 2, 3]);
        let name = ServerName::try_from("console.example.net")
            .map_err(|error| Error::General(error.to_string()))?;
        certificate.verify_server_cert(&shown, &[], &name, &[], UnixTime::now())?;
        assert_eq!(certificate.fingerprint(), None);
        certificate.remember(&shown)?;
        assert_eq!(certificate.fingerprint(), Some(Fingerprint::of(&shown)));
        let other = CertificateDer::from(vec![4, 5, 6]);
        assert!(certificate.remember(&other).is_err());
        assert_eq!(certificate.other(), Some(Fingerprint::of(&other)));
        Ok(())
    }
}
