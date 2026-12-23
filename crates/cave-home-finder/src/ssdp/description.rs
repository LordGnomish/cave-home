// SPDX-License-Identifier: Apache-2.0
//! The description of a device (`UPnP` device architecture 1.1, 2.3).

use crate::text::clean;
use quick_xml::Reader;
use quick_xml::events::{BytesRef, Event};

/// What a device says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Description {
    /// The type of the device, as in `urn:schemas-upnp-org:device:Basic:1`.
    pub kind: Option<String>,
    pub name: Option<String>,
    pub maker: Option<String>,
    pub maker_page: Option<String>,
    pub model: Option<String>,
    pub model_description: Option<String>,
    pub model_number: Option<String>,
    pub serial: Option<String>,
    pub udn: Option<String>,
    /// Only Sonos has this.
    pub room: Option<String>,
}

/// Elements inside each other. The ones that are read are at the third level,
/// and no description goes deeper than ten.
const DEEPEST: usize = 64;

impl Description {
    /// The description in `bytes`; none if it is not one. One that defines
    /// abbreviations of its own (a DTD) is refused.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let text = String::from_utf8_lossy(bytes);
        // Some devices send a mark or empty lines in front.
        let text = text.trim_start_matches('\u{feff}').trim();
        let mut reader = Reader::from_str(text);
        let mut about = Self::default();
        // The names of the elements around the place that is read.
        let mut around: Vec<String> = Vec::new();
        let mut value = String::new();
        let mut has_device = false;
        loop {
            match reader.read_event().ok()? {
                Event::Start(element) => {
                    if around.len() == DEEPEST {
                        return None;
                    }
                    around.push(local_name(element.local_name().as_ref()));
                    value.clear();
                }
                Event::Empty(element) => {
                    has_device |= around.len() == 1 && element.local_name().as_ref() == b"device";
                }
                Event::Text(piece) => value.push_str(&piece.decode().ok()?),
                Event::CData(piece) => value.push_str(&piece.decode().ok()?),
                Event::GeneralRef(name) => value.push(character(&name)),
                Event::End(_) => {
                    if let [_, device, name] = around.as_slice()
                        && device == "device"
                    {
                        about.take(name, &value);
                    }
                    has_device |= around.len() == 2 && around.last()? == "device";
                    around.pop()?;
                    value.clear();
                }
                Event::DocType(_) => return None,
                Event::Eof => break,
                Event::Decl(_) | Event::Comment(_) | Event::PI(_) => {}
            }
        }
        (around.is_empty() && has_device).then_some(about)
    }

    fn take(&mut self, name: &str, value: &str) {
        let place = match name {
            "deviceType" => &mut self.kind,
            "friendlyName" => &mut self.name,
            "manufacturer" => &mut self.maker,
            "manufacturerURL" => &mut self.maker_page,
            "modelName" => &mut self.model,
            "modelDescription" => &mut self.model_description,
            "modelNumber" => &mut self.model_number,
            "serialNumber" => &mut self.serial,
            "UDN" => &mut self.udn,
            "roomName" => &mut self.room,
            _ => return,
        };
        // The first one counts.
        if place.is_none() {
            *place = clean(value);
        }
    }
}

fn local_name(name: &[u8]) -> String {
    String::from_utf8_lossy(name).into_owned()
}

/// `&amp;`, `&#38;` and the like. One that nobody knows is no reason to know
/// nothing about the device.
fn character(reference: &BytesRef<'_>) -> char {
    if let Ok(Some(character)) = reference.resolve_char_ref() {
        return character;
    }
    match reference.decode().unwrap_or_default().as_ref() {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => char::REPLACEMENT_CHARACTER,
    }
}
