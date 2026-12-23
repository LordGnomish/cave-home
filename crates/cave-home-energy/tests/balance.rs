// SPDX-License-Identifier: Apache-2.0
//! What follows from what the parts of a house say.

use cave_home_energy::balance::{Answer, BatteryReading, House, Reading, Span};

fn part(name: &str, value: impl Into<Option<f64>>) -> Reading {
    Reading {
        name: name.to_owned(),
        value: value.into(),
    }
}

fn battery(value: f64, is_behind_roof: bool) -> BatteryReading {
    BatteryReading {
        gives: part("Battery", value),
        is_behind_roof,
    }
}

/// 4000 W from the roof, of which 500 go to the grid, 1000 into the battery
/// and 1800 to the car.
fn sunny() -> House {
    House {
        grid: Some(part("Meter", -500.0)),
        roofs: vec![part("South", 2500.0), part("East", 1500.0)],
        batteries: vec![battery(-1000.0, false)],
        cars: vec![part("Garage", 1800.0)],
    }
}

fn missing(names: &[&str]) -> Answer {
    Answer::Missing(names.iter().map(|name| (*name).to_owned()).collect())
}

#[test]
fn everything_that_comes_in_goes_somewhere() {
    let house = sunny();
    assert_eq!(house.sun(Span::Now), Answer::Known(4000.0));
    assert_eq!(house.cars(), Answer::Known(1800.0));
    assert_eq!(house.battery(), Answer::Known(-1000.0));
    assert_eq!(house.rest(Span::Now), Some(Answer::Known(700.0)));
    assert_eq!(house.to_spare(), Some(Answer::Known(500.0)));
}

/// The inverter gives 3000 W: 1000 from the panels and 2000 from the battery.
#[test]
fn a_battery_behind_the_roof_is_not_counted_twice() {
    let house = House {
        grid: Some(part("Meter", 200.0)),
        roofs: vec![part("Hybrid", 3000.0)],
        batteries: vec![battery(2000.0, true)],
        cars: Vec::new(),
    };
    assert_eq!(house.sun(Span::Now), Answer::Known(1000.0));
    assert_eq!(house.rest(Span::Now), Some(Answer::Known(3200.0)));
    let beside = House {
        batteries: vec![battery(2000.0, false)],
        ..house
    };
    assert_eq!(beside.sun(Span::Now), Answer::Known(3000.0));
    assert_eq!(beside.rest(Span::Now), Some(Answer::Known(5200.0)));
}

#[test]
fn what_a_battery_gives_to_the_grid_is_no_sun_to_spare() {
    let mut house = sunny();
    house.grid = Some(part("Meter", -2500.0));
    house.batteries = vec![battery(1000.0, false)];
    assert_eq!(house.to_spare(), Some(Answer::Known(1500.0)));
    house.batteries = vec![battery(3000.0, false)];
    assert_eq!(house.to_spare(), Some(Answer::Known(0.0)));
    house.grid = Some(part("Meter", 300.0));
    assert_eq!(house.to_spare(), Some(Answer::Known(0.0)));
}

#[test]
fn a_part_that_is_missing_is_named_and_nothing_is_guessed() {
    let mut house = sunny();
    house.roofs[1].value = None;
    assert_eq!(house.sun(Span::Now), missing(&["East"]));
    assert_eq!(house.rest(Span::Now), Some(missing(&["East"])));
    // What does not depend on it is known.
    assert_eq!(house.cars(), Answer::Known(1800.0));
    assert_eq!(house.to_spare(), Some(Answer::Known(500.0)));
    house.batteries[0].gives.value = None;
    assert_eq!(house.to_spare(), Some(missing(&["Battery"])));
    assert_eq!(house.rest(Span::Now), Some(missing(&["East", "Battery"])));
    // Two inverters with one name are named once.
    house.roofs = vec![part("Roof", None), part("Roof", None)];
    assert_eq!(house.sun(Span::Now), missing(&["Roof"]));
    house.grid = None;
    assert_eq!(house.rest(Span::Now), None);
    assert_eq!(house.to_spare(), None);
}

/// The meters are not read in the same second. More than that is a mistake.
#[test]
fn a_house_that_takes_less_than_nothing_does_not_add_up() {
    let mut house = sunny();
    house.roofs[1].value = Some(740.0);
    assert_eq!(house.rest(Span::Now), Some(Answer::Known(0.0)));
    house.roofs[1].value = Some(700.0);
    assert_eq!(house.rest(Span::Now), Some(Answer::Known(0.0)));
    house.roofs[1].value = Some(600.0);
    assert_eq!(house.rest(Span::Now), Some(Answer::DoesNotAddUp));
    // 200 kWh too little are too much for a day.
    assert_eq!(house.rest(Span::Day), Some(Answer::DoesNotAddUp));
    house.roofs[1].value = Some(799.95);
    assert_eq!(house.rest(Span::Day), Some(Answer::Known(0.0)));
}

/// The battery gives 3000 W, and 2850 of them come out of the inverter.
#[test]
fn what_an_inverter_loses_is_no_mistake() {
    let night = |roof: f64, gives: f64| House {
        grid: Some(part("Meter", 0.0)),
        roofs: vec![part("Hybrid", roof)],
        batteries: vec![battery(gives, true)],
        cars: Vec::new(),
    };
    assert_eq!(night(2850.0, 3000.0).sun(Span::Now), Answer::Known(0.0));
    assert_eq!(night(3.8, 4.0).sun(Span::Day), Answer::Known(0.0));
    // A tenth of it, and what the meters may be apart.
    assert_eq!(night(2610.0, 3000.0).sun(Span::Now), Answer::Known(0.0));
    assert_eq!(night(2590.0, 3000.0).sun(Span::Now), Answer::DoesNotAddUp);
    // One that is charged loses nothing here.
    assert_eq!(night(-3110.0, -3000.0).sun(Span::Now), Answer::DoesNotAddUp);
}
