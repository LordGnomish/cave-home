// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! What the devices behind a Somfy box are and what moves them.
//!
//! The table is the one of the integration `overkiz` of Home Assistant
//! (Apache-2.0, `COVER_DESCRIPTIONS` in `cover.py`; the release stands in
//! `parity.manifest.toml`). Two things are different. A motor of which the box
//! does not know what it moves counts as a gate until the household says what it
//! is. And one with a single button, which opens, stops and closes in turn, is
//! moved only when the household has said that it wants that.

use super::said::Device;
use super::things::Wish;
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
    /// Whether anybody may move it. One with a single button does something with
    /// each press, and nobody knows what.
    pub moves: bool,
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
        moves: true,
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

/// How far the slats of a blind with RTS go with each command, from 1 to 127.
const STEP: &[i64] = &[5];

/// A blind whose slats go a little further with each command.
const fn stepwise(key: &'static str) -> Kind {
    Kind {
        place: None,
        closed: None,
        slats: Some(Slats {
            place: None,
            open: Some((FURTHER, STEP)),
            close: Some((BACK, STEP)),
        }),
        ..kind(key, DeviceClass::Blind)
    }
}

const FURTHER: &str = "tiltPositive";
const BACK: &str = "tiltNegative";

/// A blind that has only slats, and says nothing about them.
const ONLY_SLATS: &str = "TiltOnlyVenetianBlind";

/// What no device can be asked for.
const NOTHING: &str = "";

/// A door or a gate that has one button.
const fn one_button(key: &'static str, class: DeviceClass) -> Kind {
    Kind {
        open: ONE_BUTTON,
        close: ONE_BUTTON,
        place: None,
        closed: None,
        moves: false,
        ..kind(key, class)
    }
}

/// The press of that button.
pub const ONE_BUTTON: &str = "cycle";

/// A door or a gate that says in a way of its own whether it is closed.
const fn way_in(key: &'static str, class: DeviceClass, closed: &'static str) -> Kind {
    Kind {
        place: None,
        closed: Some(closed),
        ..kind(key, class)
    }
}

const PEDESTRIAN: &str = "core:OpenClosedPedestrianState";
const UNKNOWN: &str = "core:OpenClosedUnknownState";

/// Those that are told by their `widget`.
const WIDGETS: [Kind; 27] = [
    awning("PergolaHorizontalAwning"),
    awning("PergolaHorizontalAwningUno"),
    // These two say "open" when they are closed. Their position is right.
    Kind {
        closed: None,
        ..awning("PositionableHorizontalAwningUno")
    },
    Kind {
        closed: None,
        ..kind("PositionableRollerShutterUno", DeviceClass::Shutter)
    },
    // It only says where it is to go, and takes no closure.
    Kind {
        place: Some(Axis {
            state: "core:TargetClosureState",
            set: "setDeployment",
            is_inverted: true,
        }),
        closed: None,
        ..kind("PositionableScreenUno", DeviceClass::Blind)
    },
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
    // Up and down both turn its slats until they are closed. The position that
    // somebody has saved in the motor opens them.
    Kind {
        open: NOTHING,
        close: NOTHING,
        place: None,
        slats: Some(Slats {
            place: None,
            open: Some(("my", &[])),
            close: Some(("close", &[])),
        }),
        ..kind(ONLY_SLATS, DeviceClass::Blind)
    },
    stepwise("UpDownExteriorVenetianBlind"),
    stepwise("UpDownVenetianBlind"),
    stepwise("UpDownSheerScreen"),
    // Its flaps are open at 60 of 100. At 100 they are turned to the other side.
    Kind {
        place: None,
        closed: Some("core:SlatsOpenClosedState"),
        slats: Some(Slats {
            place: ORIENTATION,
            open: Some(("setOrientation", &[40])),
            close: Some(("closeSlats", &[])),
        }),
        ..kind("BioclimaticPergola", DeviceClass::Awning)
    },
    Kind {
        closed: Some(UNKNOWN),
        ..kind("PositionableGarageDoor", DeviceClass::Garage)
    },
    way_in(
        "DiscretePositionableGarageDoor",
        DeviceClass::Garage,
        UNKNOWN,
    ),
    Kind {
        closed: Some("core:OpenClosedPartialState"),
        ..kind(
            "PositionableGarageDoorWithPartialPosition",
            DeviceClass::Garage,
        )
    },
    way_in(
        "DiscreteGateWithPedestrianPosition",
        DeviceClass::Gate,
        PEDESTRIAN,
    ),
    way_in(
        "SlidingDiscreteGateWithPedestrianPosition",
        DeviceClass::Gate,
        PEDESTRIAN,
    ),
    way_in(
        "OpenCloseGateWithPedestrianPosition",
        DeviceClass::Gate,
        PEDESTRIAN,
    ),
    way_in(
        "OpenCloseSlidingGateWithPedestrianPosition",
        DeviceClass::Gate,
        PEDESTRIAN,
    ),
    Kind {
        closed: Some(PEDESTRIAN),
        ..kind("PositionableGateWithPedestrianPosition", DeviceClass::Gate)
    },
    one_button("OpenCloseGate4T", DeviceClass::Gate),
    one_button("OpenCloseSlidingGate4T", DeviceClass::Gate),
    one_button("CyclicSlidingGateOpener", DeviceClass::Gate),
    one_button("CyclicSwingingGateOpener", DeviceClass::Gate),
    one_button("UpDownGarageDoor4T", DeviceClass::Garage),
    one_button("OpenCloseSlidingGarageDoor4T", DeviceClass::Garage),
    one_button("CyclicGarageDoor", DeviceClass::Garage),
    Kind {
        open: "up",
        close: "down",
        place: None,
        closed: None,
        ..kind(GENERIC, DeviceClass::Gate)
    },
];

/// A motor of which the box does not know what it moves.
const GENERIC: &str = "RTSGeneric";

/// `kind` with slats that go to a position, if the device has any.
const fn turning(kind: Kind) -> Kind {
    Kind {
        slats: Some(Slats {
            place: ORIENTATION,
            open: None,
            close: None,
        }),
        ..kind
    }
}

/// Those that are told by their `uiClass`.
const CLASSES: [Kind; 14] = [
    Kind {
        closed: None,
        ..turning(kind("AdjustableSlatsRollerShutter", DeviceClass::Blind))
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
    turning(kind("Pergola", DeviceClass::Awning)),
    turning(kind("RollerShutter", DeviceClass::Shutter)),
    kind("Screen", DeviceClass::Blind),
    kind("Shutter", DeviceClass::Shutter),
    kind("SwingingShutter", DeviceClass::Shutter),
    Kind {
        slats: Some(Slats {
            place: ORIENTATION,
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

    /// What `device` is, with what the household says of it.
    ///
    /// What the box calls a garage door or a gate stays one, so that nobody
    /// closes it together with the blinds. An awning goes out with "down" and
    /// comes in with "up". The box knows that of its own awnings; of any other
    /// motor that is to be one, everything is turned round.
    pub fn wished(device: &Device, wish: &Wish) -> Option<Self> {
        let mut kind = *Self::of(device)?;
        kind.moves |= wish.one_button;
        let is_sure = kind.class.is_a_way_in() && kind.key != GENERIC;
        let Some(class) = wish.class.filter(|_| !is_sure) else {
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

/// Whether `device` has only slats, which have a button for a step each way.
pub fn has_only_slats(device: &Device) -> bool {
    device.widget == ONLY_SLATS
}

/// The orders of these two buttons, and their names.
pub const STEPS: [(&str, &str, &[i64]); 2] = [
    (FURTHER, "Open tilt one step", STEP),
    (BACK, "Close tilt one step", STEP),
];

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
