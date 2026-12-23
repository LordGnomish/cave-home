// SPDX-License-Identifier: Apache-2.0
//! The messages of devices of the first generation: `CoIoT`, which is CoAP
//! (RFC 7252) with a code of its own
//! (<https://shelly-api-docs.shelly.cloud/gen1/#coiot-protocol>).

use serde_json::Value;

/// The option with the kind, the MAC address and the version of a device in it.
const DEVICE: u16 = 3332;

/// A device tells something by itself: 0.30.
const TOLD: u8 = 30;
/// A device answers: 2.05.
const ANSWERED: u8 = 69;

/// What a device of the first generation has said.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Said {
    /// The last six digits and letters of its MAC address, in capital letters:
    /// some devices say no more.
    pub mac: String,
    /// Whether nobody has asked.
    pub is_by_itself: bool,
    pub text: Value,
}

/// The question how a device is (`GET /cit/s`), in the form that aioshelly
/// 13.25.0 sends it (`block_device/coap.py`).
pub const QUESTION: &[u8] = b"\x50\x01\x00\x0a\xb3cit\x01s\xff\x00";

/// What the message `bytes` says, `None` if it is none of a device.
pub fn read(bytes: &[u8]) -> Option<Said> {
    let (head, mut rest) = bytes.split_at_checked(4)?;
    // The version is the first one, and nobody uses the token.
    let [first, code, _, _] = *head.first_chunk()?;
    let token = usize::from(first & 0x0f);
    if first >> 6 != 1 || ![TOLD, ANSWERED].contains(&code) {
        return None;
    }
    rest = rest.get(token..)?;
    let mut option: u16 = 0;
    let mut mac = None;
    loop {
        let (first, after) = rest.split_first()?;
        if *first == 0xff {
            rest = after;
            break;
        }
        let (delta, after) = long(first >> 4, after)?;
        let (length, after) = long(first & 0x0f, after)?;
        option = option.checked_add(delta)?;
        let (value, after) = after.split_at_checked(length.into())?;
        if option == DEVICE {
            mac = short_mac(std::str::from_utf8(value).ok()?);
        }
        rest = after;
    }
    let text: Value = serde_json::from_slice(rest).ok()?;
    let mac = mac?;
    let is_by_itself = code == TOLD;
    text.is_object().then_some(Said {
        mac,
        is_by_itself,
        text,
    })
}

/// A number of an option that may go on in the next bytes.
fn long(short: u8, rest: &[u8]) -> Option<(u16, &[u8])> {
    match short {
        0..=12 => Some((short.into(), rest)),
        13 => {
            let (more, rest) = rest.split_first()?;
            Some((u16::from(*more) + 13, rest))
        }
        14 => {
            let (more, rest) = rest.split_first_chunk()?;
            Some((u16::from_be_bytes(*more).checked_add(269)?, rest))
        }
        _ => None,
    }
}

/// The end of the MAC address in `SHSW-1#00005E005311#2`.
fn short_mac(device: &str) -> Option<String> {
    let mac = device.split('#').nth(1)?;
    let end = mac.get(mac.len().checked_sub(6)?..)?;
    let is_one = end.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_one.then(|| end.to_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// A message of a device, as bytes: two parts of a path, and who it is.
    fn message(code: u8, device: &str, text: &str) -> Vec<u8> {
        let mut bytes = vec![0x50, code, 0, 1, 0xb3];
        bytes.extend(b"cit\x01s");
        // 3332 - 11 = 3321 = 269 + 3052
        bytes.extend([0xed, 0x0b, 0xec]);
        bytes.extend(u8::try_from(device.len() - 13));
        bytes.extend(device.as_bytes());
        bytes.push(0xff);
        bytes.extend(text.as_bytes());
        bytes
    }

    #[test]
    fn a_device_says_who_and_how_it_is() {
        for code in [TOLD, ANSWERED] {
            let bytes = message(code, "SHSW-1#00005E005311#2", r#"{"G":[[0,1101,1]]}"#);
            let said = Said {
                mac: "005311".to_owned(),
                is_by_itself: code == TOLD,
                text: json!({"G": [[0, 1101, 1]]}),
            };
            assert_eq!(read(&bytes), Some(said));
        }
        let short = message(TOLD, "SHSW-21#a0531f#2", "{}");
        assert_eq!(read(&short).map(|said| said.mac).as_deref(), Some("A0531F"));
    }

    #[test]
    fn what_is_no_message_of_a_device_is_none() {
        let good = message(TOLD, "SHSW-1#00005E005311#2", r#"{"G":[]}"#);
        assert!(read(&good).is_some());
        // Cut off anywhere, it says nothing, and nothing goes wrong.
        for end in 0..good.len() {
            assert_eq!(read(&good[..end]), None, "{end}");
        }
        for bytes in [
            message(1, "SHSW-1#00005E005311#2", "{}"),
            message(TOLD, "SHSW-1-00005E005311", "{}"),
            message(TOLD, "SHSW-1#0053#aaaaaaaa", "{}"),
            message(TOLD, "SHSW-1#00005E005311#2", "[1]"),
            message(TOLD, "SHSW-1#00005E005311#2", "{"),
            vec![0xff; 64],
        ] {
            assert_eq!(read(&bytes), None, "{bytes:?}");
        }
    }
}
