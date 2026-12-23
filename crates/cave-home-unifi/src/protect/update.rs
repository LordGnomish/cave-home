// SPDX-License-Identifier: Apache-2.0
#[cfg(test)]
mod tests {
    use super::*;
    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use serde_json::json;
    use std::io::Write;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    fn packed(kind: u8, format: u8, deflated: bool, payload: &[u8]) -> Vec<u8> {
        let size = u32::try_from(payload.len()).unwrap_or(u32::MAX);
        let mut bytes = vec![kind, format, u8::from(deflated), 0];
        bytes.extend(size.to_be_bytes());
        bytes.extend(payload);
        bytes
    }

    fn deflate(bytes: &[u8]) -> std::io::Result<Vec<u8>> {
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes)?;
        encoder.finish()
    }

    const HEAD: &[u8] =
        br#"{"action":"update","id":"cam-1","modelKey":"camera","newUpdateId":"u-2"}"#;

    #[test]
    fn a_message_is_read_packed_or_not() -> TestResult {
        let data = br#"{"isMotionDetected":true}"#;
        let plain = [packed(1, 1, false, HEAD), packed(2, 1, false, data)].concat();
        let short = [
            packed(1, 1, true, &deflate(HEAD)?),
            packed(2, 1, true, &deflate(data)?),
        ]
        .concat();
        for message in [plain, short] {
            assert_eq!(
                Update::parse(&message)?,
                Update {
                    action: Action::Update,
                    model: "camera".to_owned(),
                    id: "cam-1".to_owned(),
                    data: json!({"isMotionDetected": true}),
                }
            );
        }
        Ok(())
    }

    /// A text or bytes instead of JSON: there is nothing in it for the home.
    #[test]
    fn another_format_says_nothing_new() -> TestResult {
        let message = [packed(1, 1, false, HEAD), packed(2, 3, false, b"\x00\x01")].concat();
        assert_eq!(Update::parse(&message)?.data, Value::Null);
        Ok(())
    }

    #[test]
    fn a_broken_message_is_an_error() {
        let head = packed(1, 1, false, HEAD);
        let mut too_long = packed(2, 1, false, b"{}");
        if let Some(size) = too_long.get_mut(4..8) {
            size.fill(0xff);
        }
        for (what, message) in [
            ("nothing", Vec::new()),
            ("no second part", head.clone()),
            (
                "a length that is not there",
                [head.clone(), too_long].concat(),
            ),
            (
                "the second part first",
                [packed(2, 1, false, b"{}"), head.clone()].concat(),
            ),
            (
                "no JSON",
                [head.clone(), packed(2, 1, false, b"{\"a\":")].concat(),
            ),
            (
                "not packed",
                [head, packed(2, 1, true, b"{\"a\":1}")].concat(),
            ),
            (
                "a head without an id",
                [
                    packed(1, 1, false, br#"{"action":"update","modelKey":"camera"}"#),
                    packed(2, 1, false, b"{}"),
                ]
                .concat(),
            ),
        ] {
            assert!(Update::parse(&message).is_err(), "{what}");
        }
    }

    /// Some kilobytes can become any number of megabytes.
    #[test]
    fn what_becomes_too_long_when_it_is_unpacked_is_an_error() -> TestResult {
        let spaces = deflate(&vec![b' '; 5 * 1024 * 1024])?;
        assert!(spaces.len() < 16 * 1024);
        let message = [packed(1, 1, false, HEAD), packed(2, 1, true, &spaces)].concat();
        let error = Update::parse(&message).err().ok_or("no error")?;
        assert!(error.to_string().contains("too long"), "{error}");
        Ok(())
    }
}
