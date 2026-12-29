// SPDX-License-Identifier: Apache-2.0
//! The drawings behind the logical icon names of [`crate::viewmodel`] and
//! [`crate::area`].
//!
//! Every one is drawn for cave-home, on a field of 24 by 24 with lines of
//! 1.75 and round ends; the style sheet gives them their colour. Where
//! something can be on or open, there are two drawings: the shape repeats
//! what the words of the tile say, for somebody who looks from across the
//! room.

/// The shapes of an icon. `on` is whether the device is on or open. A name
/// that is not known here is a plain house.
pub fn drawing(name: &str, on: bool) -> &'static str {
    match (name, on) {
        // ---- devices ----
        ("lightbulb", false) => concat!(
            r#"<path d="M9 16.8c0-1.4-.6-2.3-1.5-3.3a6.2 6.2 0 1 1 9 0c-.9 1-1.5 1.9-1.5 3.3z"/>"#,
            r#"<path d="M9.8 20.2h4.4"/>"#
        ),
        ("lightbulb", true) => concat!(
            r#"<path fill="currentColor" d="M9.5 17.4c0-1.2-.5-2-1.2-2.8a5 5 0 1 1 7.4 0c-.7.8-1.2 1.6-1.2 2.8z"/>"#,
            r#"<path d="M10.2 20.8h3.6M12 1.8v1.4M4.2 4.4l1 1M19.8 4.4l-1 1M1.9 11.4h1.4M20.7 11.4h1.4"/>"#
        ),
        ("power-plug", _) => concat!(
            r#"<path d="M9 2.8v4.7M15 2.8v4.7M12 16.9v4.3"/>"#,
            r#"<path d="M6.2 7.5h11.6v3.6a5.8 5.8 0 0 1-11.6 0z"/>"#
        ),
        ("fan", _) => concat!(
            r#"<circle cx="12" cy="12" r="1.7"/><path d="M12 10.3c-3-.9-4.2-2.9-3.6-4.9.6-2 2.9-2.9 4.8-2 2.3 1.1 2 4.4-1.2 6.9z"/>"#,
            r#"<path transform="rotate(120 12 12)" d="M12 10.3c-3-.9-4.2-2.9-3.6-4.9.6-2 2.9-2.9 4.8-2 2.3 1.1 2 4.4-1.2 6.9z"/>"#,
            r#"<path transform="rotate(240 12 12)" d="M12 10.3c-3-.9-4.2-2.9-3.6-4.9.6-2 2.9-2.9 4.8-2 2.3 1.1 2 4.4-1.2 6.9z"/>"#
        ),
        ("lock", false) => concat!(
            r#"<rect x="4.8" y="10.6" width="14.4" height="10" rx="2.6"/>"#,
            r#"<path d="M8.2 10.6V7.3a3.8 3.8 0 0 1 7.6 0v3.3M12 14.4v2.4"/>"#
        ),
        ("lock", true) => concat!(
            r#"<rect x="4.8" y="10.6" width="14.4" height="10" rx="2.6"/>"#,
            r#"<path d="M8.2 10.6V6.1a3.8 3.8 0 0 1 7.4-1.2M12 14.4v2.4"/>"#
        ),
        ("shield", false) => {
            r#"<path d="M12 2.8l7.4 2.6v5.8c0 4.6-3 8-7.4 10-4.4-2-7.4-5.4-7.4-10V5.4z"/>"#
        }
        ("shield", true) => concat!(
            r#"<path d="M12 2.8l7.4 2.6v5.8c0 4.6-3 8-7.4 10-4.4-2-7.4-5.4-7.4-10V5.4z"/>"#,
            r#"<path d="M8.4 11.8l2.6 2.6 4.8-5"/>"#
        ),
        ("blinds", false) => concat!(
            r#"<path d="M3.4 3.6h17.2M5.4 3.6v16.8h13.2V3.6"/>"#,
            r#"<path d="M5.4 7h13.2M5.4 10.3h13.2M5.4 13.6h13.2M5.4 16.9h13.2"/>"#
        ),
        ("blinds", true) => concat!(
            r#"<path d="M3.4 3.6h17.2M5.4 3.6v16.8h13.2V3.6"/>"#,
            r#"<path d="M5.4 6h13.2M5.4 8.4h13.2M12 8.4v3.2"/>"#
        ),
        ("thermostat", _) => concat!(
            r#"<path d="M9.6 13.4V5.2a2.4 2.4 0 0 1 4.8 0v8.2a4.4 4.4 0 1 1-4.8 0z"/>"#,
            r#"<path d="M12 8.4v8.8M17.6 5h2.4M17.6 8.4h1.6"/>"#
        ),
        ("camera", _) => concat!(
            r#"<rect x="2.8" y="6.8" width="18.4" height="13" rx="3"/>"#,
            r#"<path d="M8 6.8l1.4-2.6h5.2L16 6.8"/><circle cx="12" cy="13.2" r="3.4"/>"#
        ),
        ("gauge", _) => concat!(
            r#"<path d="M4.3 18.2a9 9 0 1 1 15.4 0z"/>"#,
            r#"<path d="M12 14.2l3.4-4.4M7.2 13.4h.1M9 9.4h.1"/>"#
        ),
        ("motion-sensor", _) => concat!(
            r#"<circle cx="5.6" cy="12" r="1.9"/>"#,
            r#"<path d="M10.4 8.2a5.6 5.6 0 0 1 0 7.6M14 5.2a10 10 0 0 1 0 13.6M17.6 2.6a14.2 14.2 0 0 1 0 18.8"/>"#
        ),
        ("palette", _) => concat!(
            r#"<path d="M12 3.2a8.8 8.8 0 1 0 0 17.6c1.7 0 2.1-1.2 1.6-2.3-.6-1.4.2-2.6 1.7-2.6h2.2a3.3 3.3 0 0 0 3.3-3.3c0-5.2-4-9.4-8.8-9.4z"/>"#,
            r#"<path d="M7.6 12.4h.1M9.4 8.2h.1M14.2 7.6h.1"/>"#
        ),
        ("speaker", _) => concat!(
            r#"<rect x="5.8" y="2.8" width="12.4" height="18.4" rx="2.8"/>"#,
            r#"<circle cx="12" cy="14.6" r="3.2"/><path d="M12 7h.1"/>"#
        ),
        // ---- buttons ----
        ("back", _) => {
            r#"<path d="M8.6 5.6h11.8v12.8H8.6L3.2 12zM11.8 9.4l5.2 5.2M17 9.4l-5.2 5.2"/>"#
        }
        ("minus", _) => r#"<path d="M5.6 12h12.8"/>"#,
        ("plus", _) => r#"<path d="M5.6 12h12.8M12 5.6v12.8"/>"#,
        ("previous", _) => r#"<path d="M6.4 5.8v12.4M18 6.2v11.6L9.6 12z"/>"#,
        ("next", _) => r#"<path d="M17.6 5.8v12.4M6 6.2v11.6l8.4-5.8z"/>"#,
        // ---- rooms ----
        ("sofa", _) => concat!(
            r#"<path d="M5.4 10.6V7.8a3 3 0 0 1 3-3h7.2a3 3 0 0 1 3 3v2.8"/>"#,
            r#"<path d="M5.4 14.6v-2a2 2 0 1 0-2.6 1.9v3.7h18.4v-3.7a2 2 0 1 0-2.6-1.9v2zM5.6 18.2v1.6M18.4 18.2v1.6"/>"#
        ),
        ("bed", _) => concat!(
            r#"<path d="M3 5v14.4M3 16.6h18M21 19.4v-5.2a3.4 3.4 0 0 0-3.4-3.4H3"/>"#,
            r#"<path d="M6.2 10.8V9.4a1.6 1.6 0 0 1 1.6-1.6h2.8a1.6 1.6 0 0 1 1.6 1.6v1.4"/>"#
        ),
        ("kitchen", _) => concat!(
            r#"<path d="M5 9.6h14v6.6a3.6 3.6 0 0 1-3.6 3.6H8.6A3.6 3.6 0 0 1 5 16.2z"/>"#,
            r#"<path d="M5 12.2H2.8M19 12.2h2.2M4 6.8h16M12 6.8V4.4"/>"#
        ),
        ("door", _) => {
            r#"<path d="M3.4 20.4h17.2M6.4 20.4V5a1.8 1.8 0 0 1 1.8-1.8h7.6A1.8 1.8 0 0 1 17.6 5v15.4M14 12.2h.1"/>"#
        }
        ("dots", _) => {
            r#"<circle cx="5.4" cy="12" r="1.7"/><circle cx="12" cy="12" r="1.7"/><circle cx="18.6" cy="12" r="1.7"/>"#
        }
        _ => of_a_plan(name),
    }
}

/// The same for what a family has written down: its lists and its calendars.
fn of_a_plan(name: &str) -> &'static str {
    match name {
        "list" => {
            r#"<path d="M9.4 6.6h10.2M9.4 12h10.2M9.4 17.4h10.2M4.6 6.6h1M4.6 12h1M4.6 17.4h1"/>"#
        }
        "to-tick" => r#"<circle cx="12" cy="12" r="8.4"/>"#,
        "ticked" => r#"<circle cx="12" cy="12" r="8.4"/><path d="M8.2 12.2l2.7 2.7 5-5.4"/>"#,
        "cross" => r#"<path d="M7 7l10 10M17 7L7 17"/>"#,
        "calendar" => {
            r#"<path d="M4.4 6.2h15.2v13.4H4.4zM4.4 10.4h15.2M8.4 3.8v3.6M15.6 3.8v3.6"/>"#
        }
        _ => {
            r#"<path d="M3.2 11.2L12 3.8l8.8 7.4M5.6 9.4v10.4h12.8V9.4M9.6 19.8v-4.4a2.4 2.4 0 0 1 4.8 0v4.4"/>"#
        }
    }
}

#[cfg(test)]
mod tests {
    use super::drawing;
    use crate::area::Domain;
    use crate::viewmodel::icon_name;

    #[test]
    fn every_kind_of_device_has_a_drawing_of_its_own() {
        let house = drawing("", false);
        let mut seen = vec![house];
        for domain in Domain::ALL {
            let shapes = drawing(icon_name(domain), false);
            assert!(!seen.contains(&shapes), "{domain:?}");
            seen.push(shapes);
        }
        // The rooms the documentation of `Area` names, and the view for what
        // has no room (autogen.rs).
        for room in ["sofa", "bed", "kitchen", "door", "dots", "calendar", "list"] {
            let shapes = drawing(room, false);
            assert!(!seen.contains(&shapes), "{room}");
            seen.push(shapes);
        }
    }

    #[test]
    fn what_opens_looks_different_when_it_is_open() {
        for name in ["lightbulb", "lock", "blinds"] {
            assert_ne!(drawing(name, true), drawing(name, false), "{name}");
        }
    }
}
