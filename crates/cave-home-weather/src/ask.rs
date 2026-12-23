// SPDX-License-Identifier: Apache-2.0

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use std::io::Write as _;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// About a kilometre, and no more of the place leaves the house.
    #[test]
    fn the_place_is_rounded() -> TestResult {
        for (place, expected) in [
            ((59.913_868_8, 10.752_245_4, 23.0), "lat=59.91&lon=10.75"),
            ((59.916, 10.755_1, 26.0), "lat=59.92&lon=10.76&altitude=50"),
            (
                (-33.868_82, -151.209_29, 1249.0),
                "lat=-33.87&lon=-151.21&altitude=1250",
            ),
            ((-0.004, 0.0, -430.0), "lat=0.00&lon=0.00&altitude=-450"),
            (
                (90.0, -180.0, 90_000.0),
                "lat=90.00&lon=-180.00&altitude=9000",
            ),
        ] {
            let place = Place::new(place.0, place.1, place.2)?;
            let url = address(crate::SERVICE, &place)?;
            assert_eq!(url.query(), Some(expected));
            assert_eq!(url.host_str(), Some("api.met.no"));
        }
        let place = Place::new(1.0, 1.0, 0.0)?;
        for service in [
            "",
            "api.met.no",
            "ftp://example.org/",
            "https://",
            "file:///x",
            "http://example.org/",
        ] {
            assert_eq!(
                address(service, &place),
                Err(WeatherError::Service),
                "{service}"
            );
        }
        Ok(())
    }

    #[test]
    fn a_packed_answer_is_not_longer_than_another_one() -> TestResult {
        let pack = |length: usize| -> std::io::Result<Vec<u8>> {
            let mut packed = GzEncoder::new(Vec::new(), Compression::fast());
            packed.write_all(&vec![b' '; length])?;
            packed.finish()
        };
        assert_eq!(
            unpacked(&pack(MAX_BYTES)?).map(|whole| whole.len()),
            Ok(MAX_BYTES)
        );
        assert_eq!(unpacked(&pack(MAX_BYTES + 1)?), Err(Trouble::Nonsense));
        assert_eq!(unpacked(b"no gzip"), Err(Trouble::Nonsense));
        let half = pack(1000)?;
        assert_eq!(unpacked(&half[..half.len() / 2]), Err(Trouble::Nonsense));
        Ok(())
    }
}
