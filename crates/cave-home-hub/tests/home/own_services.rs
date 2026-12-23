// SPDX-License-Identifier: Apache-2.0
//! Services that another crate offers: a helper for its timers, and an adapter
//! for its lamps.

use crate::support::{Scratch, TestError, TestResult, device, entity, within};
use cave_home_hub::service::{Asked, EntityService, Field, ServiceHandle, Whom};
use cave_home_hub::{
    Attributes, Context, ControlError, HassError, Home, Refused, SupportsResponse,
};
use serde_json::{Value, json};
use std::future::{Future, ready};
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

/// What `ask` answers.
type Answer = Result<Option<Value>, ControlError>;

/// A kitchen with timers and lamps.
struct Kitchen {
    home: Home,
    _scratch: Scratch,
}

impl Kitchen {
    /// In the kitchen are `timer.egg`, `timer.tea`, `light.shelf` and
    /// `light.hood`, in no room `timer.laundry` and `light.garden`. The shelf
    /// and the garden are lamps of `wled`, and the shelf is the device `strip`.
    fn new() -> Result<Self, TestError> {
        let scratch = Scratch::new()?;
        let home = scratch.home()?;
        home.areas().create("Kitchen")?;
        for (id, platform, of, is_in_kitchen) in [
            ("timer.egg", "timer", None, true),
            ("timer.tea", "timer", None, true),
            ("timer.laundry", "timer", None, false),
            ("light.shelf", "wled", Some("strip"), true),
            ("light.hood", "hue", None, true),
            ("light.garden", "wled", None, false),
        ] {
            let (domain, name) = id.split_once('.').ok_or("no id")?;
            let mut new = entity(domain, name, name);
            platform.clone_into(&mut new.platform);
            new.device = of.map(device);
            assert_eq!(home.add_entity(new, None)?, id);
            home.report(id, "idle", Attributes::new())?;
            let room = is_in_kitchen.then_some("kitchen");
            home.entities().set_area(id, room)?;
        }
        Ok(Self {
            home,
            _scratch: scratch,
        })
    }

    async fn call(&self, service: &str, data: Value) -> Result<Option<Value>, HassError> {
        self.ask(service, data, false).await
    }

    /// Call `service` with `data`, with an answer if somebody wants one.
    async fn ask(
        &self,
        service: &str,
        data: Value,
        wants_answer: bool,
    ) -> Result<Option<Value>, HassError> {
        let (domain, name) = service.split_once('.').unwrap_or_default();
        let services = self.home.services();
        let answer = services.call(domain, name, Some(data), None, wants_answer);
        answer.await
    }

    /// The device `strip`.
    fn strip(&self) -> String {
        let devices = self.home.devices().list();
        devices.into_iter().map(|device| device.id).collect()
    }
}

/// `timer.start` with a duration.
const START: EntityService<Option<Duration>> =
    EntityService::new("timer", "start", Whom::Domain("timer"), |fields| {
        fields.get("duration").map(Field::duration).transpose()
    })
    .takes(&["duration"]);

/// `wled.preset` with the number of one.
const PRESET: EntityService<i64> = EntityService::new(
    "wled",
    "preset",
    Whom::Platform {
        platform: "wled",
        domain: "light",
    },
    |fields| fields.need("preset")?.whole_in(1..=250),
)
.takes(&["preset"]);

/// Who has been asked for what, by entity id and in the order of the ids.
struct Noted<T>(UnboundedReceiver<(Asked, T)>);

impl<T> Noted<T> {
    /// The entities that were asked since the last look, whether each of them
    /// was named, and for what.
    fn all(&mut self) -> Vec<(String, bool, T)> {
        let mut all = Vec::new();
        while let Ok((asked, wanted)) = self.0.try_recv() {
            all.push((asked.entity.id, asked.is_named, wanted));
        }
        all.sort_by(|(one, ..), (other, ..)| one.cmp(other));
        all
    }
}

/// An `ask` that notes everything and answers nothing.
fn notes<T: Send + 'static>() -> (impl Fn(Asked, T) -> std::future::Ready<Answer>, Noted<T>) {
    let (sender, asked): (UnboundedSender<(Asked, T)>, _) = unbounded_channel();
    let ask = move |asked: Asked, wanted: T| {
        let _ = sender.send((asked, wanted));
        ready(Ok(None))
    };
    (ask, Noted(asked))
}

#[tokio::test]
async fn a_service_of_a_helper_is_for_entities_rooms_and_devices() -> TestResult {
    let kitchen = Kitchen::new()?;
    let (ask, mut noted) = notes();
    let _start = kitchen.home.add_service(START, ask)?;
    let minute = Some(Duration::from_secs(60));
    let who = |id: &str, is_named, wanted| (id.to_owned(), is_named, wanted);
    for (data, expected) in [
        (
            json!({ "entity_id": "timer.egg" }),
            vec![who("timer.egg", true, None)],
        ),
        (
            json!({ "entity_id": "Timer.Egg, timer.laundry", "duration": 60 }),
            vec![
                who("timer.egg", true, minute),
                who("timer.laundry", true, minute),
            ],
        ),
        (
            json!({ "area_id": "kitchen", "duration": "00:01:00" }),
            vec![
                who("timer.egg", false, minute),
                who("timer.tea", false, minute),
            ],
        ),
        (
            json!({ "area_id": ["kitchen"], "entity_id": ["timer.tea", "timer.laundry"] }),
            vec![
                who("timer.egg", false, None),
                who("timer.laundry", true, None),
                who("timer.tea", true, None),
            ],
        ),
        (
            json!({ "entity_id": "all" }),
            vec![
                who("timer.egg", false, None),
                who("timer.laundry", false, None),
                who("timer.tea", false, None),
            ],
        ),
        (
            json!({ "entity_id": "all", "exclude": { "area_id": "kitchen" } }),
            vec![who("timer.laundry", false, None)],
        ),
        // Nobody of them is a timer, or there.
        (json!({ "device_id": kitchen.strip() }), vec![]),
        (json!({ "entity_id": ["light.hood", "timer.gone"] }), vec![]),
    ] {
        kitchen.call("timer.start", data.clone()).await?;
        assert_eq!(noted.all(), expected, "{data}");
    }
    // One that is not available is not asked either.
    kitchen.home.set_available("timer.egg", false)?;
    kitchen
        .call("timer.start", json!({ "area_id": "kitchen" }))
        .await?;
    assert_eq!(noted.all(), [who("timer.tea", false, None)]);
    Ok(())
}

#[tokio::test]
async fn a_service_of_an_adapter_is_for_the_entities_it_has_added() -> TestResult {
    let kitchen = Kitchen::new()?;
    let (ask, mut noted) = notes();
    let _preset = kitchen.home.add_service(PRESET, ask)?;
    let shelf = |is_named| ("light.shelf".to_owned(), is_named, 7);
    let garden = ("light.garden".to_owned(), false, 7);
    for (mut data, expected) in [
        (
            json!({ "entity_id": ["light.shelf", "light.hood"] }),
            vec![shelf(true)],
        ),
        (json!({ "area_id": "kitchen" }), vec![shelf(false)]),
        (json!({ "device_id": kitchen.strip() }), vec![shelf(false)]),
        (json!({ "entity_id": "all" }), vec![garden, shelf(false)]),
    ] {
        data["preset"] = json!("7");
        kitchen.call("wled.preset", data.clone()).await?;
        assert_eq!(noted.all(), expected, "{data}");
    }
    Ok(())
}

/// The words are those of the services of the home.
#[tokio::test]
async fn a_call_that_is_none_is_refused_before_anybody_is_asked() -> TestResult {
    let kitchen = Kitchen::new()?;
    let (ask, mut noted) = notes();
    let _preset = kitchen.home.add_service(PRESET, ask)?;
    let shelf = "light.shelf";
    for (data, expected) in [
        (
            json!({ "entity_id": shelf }),
            "wled.preset needs a `preset`",
        ),
        (
            json!({ "entity_id": shelf, "preset": 0 }),
            "wled.preset takes 1 to 250 for `preset`",
        ),
        (
            json!({ "entity_id": shelf, "preset": 1, "speed": 5 }),
            "wled.preset does not take `speed`",
        ),
        (
            json!({ "preset": 1 }),
            "wled.preset needs an `entity_id`, an `area_id` or a `device_id`: whom it is for",
        ),
        (
            json!({ "floor_id": "ground", "preset": 1 }),
            "wled.preset cannot be for a `floor_id`: your home has no floors yet",
        ),
    ] {
        let refused = kitchen.call("wled.preset", data.clone()).await;
        let expected = HassError::ServiceValidationError(expected.to_owned());
        assert_eq!(
            refused.map_err(|error| error.to_string()),
            Err(expected.to_string()),
            "{data}"
        );
        assert_eq!(noted.all(), [], "{data}");
    }
    Ok(())
}

/// Whoever is named and cannot do it is an error, whoever is only found is
/// left out. Every other reason is an error for both, and the others are asked
/// all the same.
#[tokio::test]
async fn who_cannot_do_it_is_an_error_only_by_its_name() -> TestResult {
    let kitchen = Kitchen::new()?;
    let service = |name| EntityService::new("timer", name, Whom::Domain("timer"), |_| Ok(()));
    let but_egg = |error: ControlError| {
        move |asked: Asked, ()| {
            let is_egg = asked.entity.id == "timer.egg";
            ready(if is_egg { Err(error.clone()) } else { Ok(None) })
        }
    };
    let home = &kitchen.home;
    let unreachable = ControlError::Unreachable("no power".to_owned());
    let unsuitable = ControlError::Unsuitable("it is boiled already".to_owned());
    let not_done = ControlError::NotDone("its spring is stuck".to_owned());
    let _handles = [
        home.add_service(service("cancel"), but_egg(ControlError::NotSupported))?,
        home.add_service(service("pause"), but_egg(unreachable))?,
        home.add_service(service("finish"), but_egg(unsuitable))?,
        home.add_service(service("start"), but_egg(not_done))?,
    ];
    let (ask, mut noted) = notes();
    let _louder = home.add_service(service("louder").needs(&[2, 4 | 8]), ask)?;
    let named = json!({ "entity_id": ["timer.egg", "timer.tea"] });
    let found = json!({ "area_id": "kitchen" });
    for (name, data, expected) in [
        (
            "timer.cancel",
            &named,
            Some("timer.egg: the device cannot do that"),
        ),
        ("timer.cancel", &found, None),
        (
            "timer.pause",
            &named,
            Some("timer.egg: the device cannot be reached: no power"),
        ),
        (
            "timer.pause",
            &found,
            Some("timer.egg: the device cannot be reached: no power"),
        ),
        (
            "timer.finish",
            &found,
            Some("timer.egg: it is boiled already"),
        ),
        (
            "timer.start",
            &named,
            Some("timer.egg: the device has not done it: its spring is stuck"),
        ),
        (
            "timer.start",
            &found,
            Some("timer.egg: the device has not done it: its spring is stuck"),
        ),
        (
            "timer.louder",
            &named,
            Some("timer.egg: the device cannot do that"),
        ),
        ("timer.louder", &found, None),
    ] {
        let answer = kitchen.call(name, data.clone()).await;
        let failed = match answer {
            Err(HassError::Other(message)) => Some(message),
            other => other?.map(|answer| answer.to_string()),
        };
        assert_eq!(failed.as_deref(), expected, "{name} {data}");
    }
    assert_eq!(noted.all(), []);
    // Who has said that it can do it is asked.
    for (features, is_asked) in [(2, true), (4, false), (12, true), (13, true)] {
        let can = ("supported_features".to_owned(), json!(features));
        home.report("timer.tea", "idle", Attributes::from([can]))?;
        kitchen.call("timer.louder", found.clone()).await?;
        assert_eq!(noted.all().len(), usize::from(is_asked), "{features}");
    }
    Ok(())
}

#[tokio::test]
async fn an_answer_has_that_of_every_entity() -> TestResult {
    let kitchen = Kitchen::new()?;
    let left = EntityService::new("timer", "left", Whom::Domain("timer"), |_| Ok(()))
        .answers(SupportsResponse::Optional);
    let _left = kitchen.home.add_service(left, |asked, ()| {
        let is_tea = asked.entity.id == "timer.tea";
        let left = asked.wants_answer.then(|| json!({ "seconds": 90 }));
        ready(Ok(left.filter(|_| is_tea)))
    })?;
    let found = json!({ "area_id": "kitchen" });
    assert_eq!(
        kitchen.ask("timer.left", found.clone(), true).await?,
        Some(json!({ "timer.egg": null, "timer.tea": { "seconds": 90 } }))
    );
    assert_eq!(kitchen.ask("timer.left", found, false).await?, None);
    // Nobody is there to answer.
    let nobody = json!({ "entity_id": "none" });
    assert_eq!(kitchen.call("timer.left", nobody.clone()).await?, None);
    let refused = kitchen.ask("timer.left", nobody, true).await;
    assert!(refused.is_err(), "{refused:?}");
    // A service without answers says so.
    let (ask, mut noted) = notes();
    let _start = kitchen.home.add_service(START, ask)?;
    let egg = json!({ "entity_id": "timer.egg" });
    let refused = kitchen.ask("timer.start", egg, true).await;
    assert!(refused.is_err(), "{refused:?}");
    assert_eq!(noted.all(), []);
    Ok(())
}

/// Who is only found and cannot do it has not been asked, and has no place in
/// the answer.
#[tokio::test]
async fn who_is_left_out_is_not_in_the_answer() -> TestResult {
    let kitchen = Kitchen::new()?;
    let left = EntityService::new("timer", "left", Whom::Domain("timer"), |_| Ok(()))
        .answers(SupportsResponse::Only);
    let _left = kitchen.home.add_service(left, |asked, ()| {
        let is_tea = asked.entity.id == "timer.tea";
        ready(if is_tea {
            Ok(Some(json!(90)))
        } else {
            Err(ControlError::NotSupported)
        })
    })?;
    let found = json!({ "area_id": "kitchen" });
    let answer = kitchen.ask("timer.left", found.clone(), true).await?;
    assert_eq!(answer, Some(json!({ "timer.tea": 90 })));
    // The tea is ready, and nobody has an answer any more.
    kitchen.home.set_available("timer.tea", false)?;
    let refused = kitchen.ask("timer.left", found, true).await;
    let expected = "service validation error: timer.left has nobody to give an answer";
    assert_eq!(
        refused.err().map(|error| error.to_string()).as_deref(),
        Some(expected)
    );
    Ok(())
}

/// What a service does may depend on what the entity has said.
#[tokio::test]
async fn a_service_sees_what_an_entity_has_reported() -> TestResult {
    let kitchen = Kitchen::new()?;
    let look = EntityService::new("timer", "look", Whom::Domain("timer"), |_| Ok(()));
    let look = look.answers(SupportsResponse::Optional);
    let _handle = kitchen.home.add_service(look, |asked, ()| {
        let timer = asked.entity;
        let can = [1, 2, 3, 6, 9].map(|features| timer.can(features));
        ready(Ok(Some(json!({
            "is": [timer.is("active"), timer.is("idle")],
            "left": timer.number("left"),
            "sounds": timer.words("sounds"),
            "features": timer.features(),
            "can": can,
        }))))
    })?;
    let looks = [
        ("supported_features", json!(6)),
        ("left", json!(12.5)),
        ("sounds", json!(["bell", 3, "horn"])),
    ];
    let looks = looks.map(|(name, value)| (name.to_owned(), value));
    kitchen
        .home
        .report("timer.egg", "active", Attributes::from(looks))?;
    // More than there are is nonsense.
    let nonsense = [("supported_features".to_owned(), json!(0x1_0000_0006_u64))];
    kitchen
        .home
        .report("timer.tea", "idle", Attributes::from(nonsense))?;
    let both = json!({ "entity_id": ["timer.egg", "timer.tea"] });
    let answer = kitchen.ask("timer.look", both, true).await?;
    let expected = json!({
        "timer.egg": {
            "is": [true, false], "left": 12.5, "sounds": ["bell", "horn"], "features": 6,
            // Any of them is enough.
            "can": [false, true, true, true, false],
        },
        "timer.tea": {
            "is": [false, true], "left": null, "sounds": [], "features": null,
            "can": [false, false, false, false, false],
        },
    });
    assert_eq!(answer, Some(expected));
    Ok(())
}

/// Also when the adapter has started again before the one before it was gone.
#[tokio::test]
async fn a_service_goes_with_whoever_has_offered_it() -> TestResult {
    let kitchen = Kitchen::new()?;
    let home = &kitchen.home;
    let offer = || -> Result<(ServiceHandle, Noted<_>), Refused> {
        let (ask, noted) = notes();
        Ok((home.add_service(PRESET, ask)?, noted))
    };
    let is_there = || home.services().has_service("wled", "preset");
    let data = json!({ "entity_id": "light.shelf", "preset": 1 });

    let (first, _) = offer()?;
    assert!(is_there());
    drop(first);
    assert!(!is_there());
    assert!(kitchen.call("wled.preset", data.clone()).await.is_err());

    let (first, mut before) = offer()?;
    let (second, mut after) = offer()?;
    kitchen.call("wled.preset", data.clone()).await?;
    drop(first);
    kitchen.call("wled.preset", data).await?;
    assert_eq!((before.all().len(), after.all().len()), (0, 2));
    drop(second);
    assert!(!is_there());

    // Also one that is still held when the home stops, with all that it owns:
    // the task of an adapter waits until nobody can ask it for anything.
    let (third, mut noted) = offer()?;
    home.stop().await?;
    drop(third);
    assert!(!is_there());
    assert!(within(noted.0.recv()).await?.is_none());
    assert_eq!(offer().err(), Some(Refused::Stopped));
    Ok(())
}

#[tokio::test]
async fn nobody_takes_the_place_of_a_service_of_the_home() -> TestResult {
    let kitchen = Kitchen::new()?;
    for (domain, name) in [
        ("light", "turn_on"),
        ("cover", "toggle"),
        ("homeassistant", "turn_off"),
        // Nobody can tell the two apart in a call.
        ("Light", "turn_on"),
        ("light", "Turn_ON"),
    ] {
        let service = EntityService::new(domain, name, Whom::Domain("light"), |_| Ok(()));
        let refused = kitchen.home.add_service(service, |_, ()| ready(Ok(None)));
        let own = format!("{domain}.{name}").to_lowercase();
        assert_eq!(refused.err(), Some(Refused::OwnService(own)));
        assert!(kitchen.home.services().has_service(domain, name));
    }
    // In the same domain there is room for more.
    let service = EntityService::new("light", "wink", Whom::Domain("light"), |_| Ok(()));
    let _wink = kitchen.home.add_service(service, |_, ()| ready(Ok(None)))?;
    kitchen
        .call("light.wink", json!({ "entity_id": "all" }))
        .await?;
    // One with a capital letter is one like the others, and goes like them.
    let service = EntityService::new("Wled", "Wink", Whom::Domain("light"), |_| Ok(()));
    let wink = kitchen.home.add_service(service, |_, ()| ready(Ok(None)))?;
    kitchen
        .call("wled.wink", json!({ "entity_id": "all" }))
        .await?;
    drop(wink);
    assert!(!kitchen.home.services().has_service("wled", "wink"));
    Ok(())
}

/// `ask` knows who called and how the entity was, and can report how it is now
/// before the call is over.
#[tokio::test]
async fn a_helper_reports_its_state_by_itself() -> TestResult {
    let kitchen = Kitchen::new()?;
    let guests = kitchen
        .home
        .add_entity(entity("input_boolean", "1", "Guests"), None)?;
    kitchen.home.report(&guests, "off", Attributes::new())?;
    let (sender, mut asked) = unbounded_channel();
    let on = EntityService::new(
        "input_boolean",
        "turn_on",
        Whom::Domain("input_boolean"),
        |_| Ok(()),
    );
    let home = kitchen.home.clone();
    let _on = kitchen.home.add_service(on, move |one: Asked, ()| {
        let reported = home.report(&one.entity.id, "on", Attributes::new());
        let _ = sender.send((one.context, one.entity.state.state));
        done(reported)
    })?;
    // The general service finds it, as it finds a lamp.
    let context = Context::new();
    let data = json!({ "entity_id": guests });
    let services = kitchen.home.services();
    let general = "homeassistant";
    let answer = services.call(general, "turn_on", Some(data), Some(context.clone()), false);
    answer.await?;
    let (why, was) = asked.try_recv()?;
    assert_eq!((why.id, was.as_str()), (context.id, "off"));
    assert!(kitchen.home.states().is_state(&guests, "on"));
    Ok(())
}

/// Of a service that somebody else offers the home knows by asking it what it
/// takes.
#[tokio::test]
async fn a_general_service_tells_a_helper_what_it_takes() -> TestResult {
    let kitchen = Kitchen::new()?;
    let on = EntityService::new("timer", "turn_on", Whom::Domain("timer"), |fields| {
        fields.get("rings").map(Field::yes_or_no).transpose()?;
        fields.get("duration").map(Field::duration).transpose()
    });
    let (ask, mut noted) = notes();
    let on = on.takes(&["duration", "rings"]);
    let _on = kitchen.home.add_service(on, ask)?;
    let minute = Some(Duration::from_secs(60));
    for (name, value, expected) in [
        // How bright is for the lamps in the kitchen.
        ("brightness", json!(7), None),
        ("duration", json!(60), minute),
        // Nobody else in any home takes that.
        ("rings", json!(true), None),
    ] {
        let mut data = json!({ "area_id": "kitchen" });
        data[name] = value;
        kitchen.call("homeassistant.turn_on", data).await?;
        let both = ["timer.egg", "timer.tea"].map(|id| (id.to_owned(), false, expected));
        assert_eq!(noted.all(), both, "{name}");
    }
    // Whom the call leaves out it hears as well.
    let but = json!({ "area_id": "kitchen", "exclude": { "entity_id": "timer.egg" } });
    kitchen.call("homeassistant.turn_on", but).await?;
    assert_eq!(noted.all(), [("timer.tea".to_owned(), false, None)]);
    // Nor does anybody take it like this. What else can be told how long, a siren,
    // is not in the kitchen.
    for (name, expected) in [
        (
            "duration",
            "light.turn_on does not take `duration`; timer.turn_on takes seconds, or a time like \
             `00:01:30`, for `duration`",
        ),
        ("rings", "timer.turn_on takes `true` or `false` for `rings`"),
    ] {
        let mut soon = json!({ "area_id": "kitchen" });
        soon[name] = json!("soon");
        let refused = kitchen.call("homeassistant.turn_on", soon).await;
        let said = refused.err().map(|error| error.to_string());
        assert_eq!(said, Some(format!("service validation error: {expected}")));
    }
    assert_eq!(noted.all(), []);
    Ok(())
}

fn done(reported: Result<(), Refused>) -> impl Future<Output = Answer> + Send {
    let done = reported.map(|()| None);
    ready(done.map_err(|error| ControlError::Unreachable(error.to_string())))
}
