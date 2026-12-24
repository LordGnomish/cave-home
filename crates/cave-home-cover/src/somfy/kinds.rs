// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! What the devices behind a Somfy box are and what moves them.
//!
//! The table is the one of the integration `overkiz` of Home Assistant
//! (Apache-2.0, release 2026.5.2, `COVER_DESCRIPTIONS` in `cover.py`), with
//! `RTSGeneric` and the two `…Uno` as release 2026.12.3 has them. Two things
//! are different: a device that can stop can stop whatever it is, and a motor of
//! which the box does not know what it moves counts as a gate until the
//! household says what it is.

use super::said::Device;
use crate::DeviceClass;

/// A kind of device that opens and closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kind {
    /// Its `widget`, or its `uiClass` if none of the widgets is it.
    key: &'static str,
    pub class: DeviceClass,
    pub open: &'static str,
    pub close: &'static str,
    pub place: Option<Axis>,
    /// The state that says whether it is closed.
    pub closed: Option<&'static str>,
    pub slats: Option<Slats>,
}

/// How far something is, from 0 to 100.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Axis {
    pub state: &'static str,
    pub set: &'static str,
    /// Whether 100 is closed, as in most states of the box.
    pub is_inverted: bool,
}

/// The slats of a blind or of a pergola.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slats {
    pub place: Option<Axis>,
    pub open: Option<Step>,
    pub close: Option<Step>,
}

/// A command with its parameters.
pub type Step = (&'static str, &'static [i64]);

const CLOSURE: Option<Axis> = Some(Axis {
    state: "core:ClosureState",
    set: "setClosure",
    is_inverted: true,
});

const DEPLOYMENT: Option<Axis> = Some(Axis {
    state: "core:DeploymentState",
    set: "setDeployment",
    is_inverted: false,
});

const ORIENTATION: Option<Axis> = Some(Axis {
    state: "core:SlateOrientationState",
    set: "setOrientation",
    is_inverted: true,
});

const OPEN_CLOSED: Option<&str> = Some("core:OpenClosedState");

const fn kind(key: &'static str, class: DeviceClass) -> Kind {
    Kind {
        key,
        class,
        open: "open",
        close: "close",
        place: CLOSURE,
        closed: OPEN_CLOSED,
        slats: None,
    }
}

const fn awning(key: &'static str) -> Kind {
    Kind {
        open: "deploy",
        close: "undeploy",
        place: DEPLOYMENT,
        ..kind(key, DeviceClass::Awning)
    }
}

/// A blind whose slats go a little further with each command.
const fn stepwise(key: &'static str, step: &'static [i64], closed: Option<&'static str>) -> Kind {
    Kind {
        place: None,
        closed,
        slats: Some(Slats {
            place: None,
            open: Some(("tiltPositive", step)),
            close: Some(("tiltNegative", step)),
        }),
        ..kind(key, DeviceClass::Blind)
    }
}

/// Those that are told by their `widget`.
const WIDGETS: [Kind; 12] = [
    awning("PergolaHorizontalAwning"),
    awning("PergolaHorizontalAwningUno"),
    // Its lower edge moves by itself, and is shown like slats.
    Kind {
        open: "upperOpen",
        close: "upperClose",
        place: Some(Axis {
            state: "core:UpperClosureState",
            set: "setUpperClosure",
            is_inverted: true,
        }),
        closed: Some("core:UpperOpenClosedState"),
        slats: Some(Slats {
            place: Some(Axis {
                state: "core:LowerClosureState",
                set: "setLowerClosure",
                is_inverted: true,
            }),
            open: Some(("lowerOpen", &[])),
            close: Some(("lowerClose", &[])),
        }),
        ..kind("PositionableDualRollerShutter", DeviceClass::Shutter)
    },
    stepwise("TiltOnlyVenetianBlind", &[1, 0], OPEN_CLOSED),
    // How far, from 1 to 127, and how fast, from 1 to 15.
    stepwise("UpDownExteriorVenetianBlind", &[15, 1], None),
    stepwise("UpDownVenetianBlind", &[15, 1], None),
    Kind {
        closed: Some("core:OpenClosedUnknownState"),
        ..kind("PositionableGarageDoor", DeviceClass::Garage)
    },
    Kind {
        closed: Some("core:OpenClosedPartialState"),
        ..kind(
            "PositionableGarageDoorWithPartialPosition",
            DeviceClass::Garage,
        )
    },
    Kind {
        place: None,
        closed: Some("core:OpenClosedPedestrianState"),
        ..kind("DiscreteGateWithPedestrianPosition", DeviceClass::Gate)
    },
    Kind {
        open: "up",
        close: "down",
        place: None,
        closed: None,
        ..kind(GENERIC, DeviceClass::Gate)
    },
    // These two say "open" when they are closed. Their position is right.
    Kind {
        closed: None,
        ..awning("PositionableHorizontalAwningUno")
    },
    Kind {
        closed: None,
        ..kind("PositionableRollerShutterUno", DeviceClass::Shutter)
    },
];

/// A motor of which the box does not know what it moves.
const GENERIC: &str = "RTSGeneric";

/// Those that are told by their `uiClass`.
const CLASSES: [Kind; 14] = [
    Kind {
        closed: None,
        slats: Some(Slats {
            place: ORIENTATION,
            open: None,
            close: None,
        }),
        ..kind("AdjustableSlatsRollerShutter", DeviceClass::Blind)
    },
    awning("Awning"),
    kind("Curtain", DeviceClass::Curtain),
    kind("ExteriorScreen", DeviceClass::Blind),
    Kind {
        slats: Some(Slats {
            place: ORIENTATION,
            open: Some(("tiltDown", &[])),
            close: Some(("tiltUp", &[])),
        }),
        ..kind("ExteriorVenetianBlind", DeviceClass::Blind)
    },
    kind("GarageDoor", DeviceClass::Garage),
    Kind {
        place: None,
        ..kind("Gate", DeviceClass::Gate)
    },
    Kind {
        place: None,
        closed: Some("core:SlatsOpenClosedState"),
        slats: Some(Slats {
            place: ORIENTATION,
            open: Some(("openSlats", &[])),
            close: Some(("closeSlats", &[])),
        }),
        ..kind("Pergola", DeviceClass::Awning)
    },
    kind("RollerShutter", DeviceClass::Shutter),
    kind("Screen", DeviceClass::Blind),
    kind("Shutter", DeviceClass::Shutter),
    kind("SwingingShutter", DeviceClass::Shutter),
    Kind {
        place: None,
        slats: Some(Slats {
            place: None,
            open: Some(("tiltUp", &[])),
            close: Some(("tiltDown", &[])),
        }),
        ..kind("VenetianBlind", DeviceClass::Blind)
    },
    kind("Window", DeviceClass::Window),
];

impl Kind {
    /// What `device` is by itself, `None` if it does not open or close.
    fn of(device: &Device) -> Option<&'static Self> {
        const ALL: (&[Kind], &[Kind]) = (&WIDGETS, &CLASSES);
        let mut widgets = ALL.0.iter();
        let mut classes = ALL.1.iter();
        widgets
            .find(|kind| kind.key == device.widget)
            .or_else(|| classes.find(|kind| kind.key == device.class))
    }

    /// What `device` is, when the household says that it is a `wish`.
    ///
    /// What the box calls a garage door or a gate stays one, so that nobody
    /// closes it together with the blinds. An awning goes out with "down" and
    /// comes in with "up". The box knows that of its own awnings; of any other
    /// motor that is to be one, everything is turned round.
    pub fn wished(device: &Device, wish: Option<DeviceClass>) -> Option<Self> {
        let kind = *Self::of(device)?;
        let is_sure = kind.class.is_a_way_in() && kind.key != GENERIC;
        let Some(class) = wish.filter(|_| !is_sure) else {
            return Some(kind);
        };
        let is_turned = class == DeviceClass::Awning && kind.class != DeviceClass::Awning;
        if !is_turned {
            return Some(Self { class, ..kind });
        }
        Some(Self {
            class,
            open: kind.close,
            close: kind.open,
            place: kind.place.map(|axis| Axis {
                is_inverted: !axis.is_inverted,
                ..axis
            }),
            // These speak of a shutter.
            closed: None,
            slats: None,
            ..kind
        })
    }
}

impl Axis {
    /// A number of the box as a number of the home, and the other way round.
    pub const fn turned(&self, percent: u8) -> u8 {
        if self.is_inverted {
            100_u8.saturating_sub(percent)
        } else {
            percent
        }
    }
}
