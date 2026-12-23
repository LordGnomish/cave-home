// SPDX-License-Identifier: Apache-2.0
//! Values as Python has them: which go together, and what comes out.
//!
//! The functions behind the operators of a template
//! ([`super::operators`]), and the filters and tests that Home Assistant or
//! Python understand differently from the engine. What Python refuses is an
//! error here as well: a condition with an error is not met.
//!
//! # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/template/extensions/{type_cast,math,state}.py`

use std::cmp::Ordering;
use std::sync::Arc;

use minijinja::value::{Kwargs, Rest, Value, ValueKind};
use minijinja::{Environment, Error, ErrorKind, State, filters};

use super::operators::{COMPARE, MINUS, POWER, PRODUCT, SUM};
use crate::num::i64_to_f64;
use crate::state::{STATE_UNAVAILABLE, STATE_UNKNOWN, StateMachine};

type Answer = Result<Value, Error>;

/// Puts everything of this file into `env`, with the states of `sm`.
pub(super) fn register(env: &mut Environment<'static>, sm: &Arc<StateMachine>) {
    env.add_function(COMPARE, |parts: Rest<Value>| compare(&parts));
    env.add_function(SUM, |parts: Rest<Value>| in_turn(&parts, added));
    env.add_function(PRODUCT, |parts: Rest<Value>| in_turn(&parts, multiplied));
    env.add_function(POWER, |parts: Rest<Value>| in_turn(&parts, raised));
    env.add_function(MINUS, |signs: u32, value: Value| minus(signs, &value));

    env.add_filter("float", |value: Value, given: Rest<Value>| {
        float(&value, &Given::new(given, &["default"])?)
    });
    env.add_filter("int", |value: Value, given: Rest<Value>| {
        int(&value, &Given::new(given, &["default"])?)
    });
    env.add_filter("round", |value: Value, given: Rest<Value>| {
        round(
            &value,
            &Given::new(given, &["precision", "method", "default"])?,
        )
    });
    env.add_filter("abs", |value: Value| absolute(&value));
    env.add_filter("sum", |value: Value| sum(&value));
    env.add_filter("first", |value: Value| {
        items(&value).map(|items| items.into_iter().next().unwrap_or(Value::UNDEFINED))
    });
    env.add_filter("last", |value: Value| {
        items(&value).map(|items| items.into_iter().last().unwrap_or(Value::UNDEFINED))
    });
    env.add_filter("min", |value: Value| most(&value, Ordering::Less));
    env.add_filter("max", |value: Value| most(&value, Ordering::Greater));
    env.add_filter("sort", |value: Value, given: Rest<Value>| {
        sort(&value, &Given::new(given, &["reverse"])?)
    });

    for (names, operator) in [
        (["==", "eq", "equalto"], "=="),
        (["!=", "ne", "ne"], "!="),
        (["<", "lt", "lessthan"], "<"),
        (["<=", "le", "le"], "<="),
        ([">", "gt", "greaterthan"], ">"),
        ([">=", "ge", "ge"], ">="),
        (["in", "in", "in"], "in"),
    ] {
        for name in names {
            env.add_test(name, move |left: Value, right: Value| {
                holds(&left, operator, &right)
            });
        }
    }
    env.add_test("number", |value: Value| Number::of(&value).is_some());
    env.add_test("odd", |value: Value| {
        multiplied(&value, "%", &Value::from(2)).map(|rest| is_equal(&rest, &Value::from(1)))
    });
    env.add_test("even", |value: Value| {
        multiplied(&value, "%", &Value::from(2)).map(|rest| is_equal(&rest, &Value::from(0)))
    });
    env.add_test("divisibleby", |value: Value, by: Value| {
        multiplied(&value, "%", &by).map(|rest| is_equal(&rest, &Value::from(0)))
    });
    env.add_test("lower", |value: Value| is_all(&value, char::is_lowercase));
    env.add_test("upper", |value: Value| is_all(&value, char::is_uppercase));
    env.add_test("sequence", |value: Value| {
        matches!(
            value.kind(),
            ValueKind::String | ValueKind::Seq | ValueKind::Map | ValueKind::Undefined
        )
    });
    env.add_test("iterable", |value: Value| is_iterable(&value));

    register_lists(env);
    register_states(env, sm);
}

/// The filters that go through a list are the engine's. What differs is what
/// is no list: `none` is an empty one for the engine and an error in Python,
/// and those that pick or change things do not even look at a 0 or a no.
fn register_lists(env: &mut Environment<'static>) {
    let filters = [
        ("list", Value::from_function(filters::list), false),
        ("length", Value::from_function(filters::length), false),
        ("count", Value::from_function(filters::length), false),
        ("join", Value::from_function(filters::join), false),
        ("reverse", Value::from_function(filters::reverse), false),
        ("unique", Value::from_function(filters::unique), false),
        ("batch", Value::from_function(filters::batch), false),
        ("slice", Value::from_function(filters::slice), false),
        ("map", Value::from_function(filters::map), true),
        ("select", Value::from_function(filters::select), true),
        ("reject", Value::from_function(filters::reject), true),
        (
            "selectattr",
            Value::from_function(filters::selectattr),
            true,
        ),
        (
            "rejectattr",
            Value::from_function(filters::rejectattr),
            true,
        ),
    ];
    for (name, filter, takes_nothing) in filters {
        env.add_filter(name, move |state: &State, given: Rest<Value>| {
            let list = given.first().unwrap_or(&Value::UNDEFINED);
            if takes_nothing && !list.is_true() {
                Ok(Value::from(Vec::<Value>::new()))
            } else if is_iterable(list) {
                filter.call(state, &given)
            } else {
                Err(error(format!("`{name}` got nothing it could go through")))
            }
        });
    }
}

/// The functions for states can stand behind a list as well, as a filter or
/// as a test: `select('is_state', 'on')`, `map('states')`.
fn register_states(env: &mut Environment<'static>, sm: &Arc<StateMachine>) {
    let states = sm.clone();
    let is_state = move |id: &str, wanted: Value| {
        let state = states.get(id).map(|state| state.state);
        state.is_some_and(|state| is_one_of(&state, &wanted))
    };
    env.add_function("is_state", is_state.clone());
    env.add_test("is_state", is_state);

    let states = sm.clone();
    let has_value = move |id: &str| {
        let state = states.get(id).map(|state| state.state);
        state.is_some_and(|state| !matches!(state.as_str(), STATE_UNAVAILABLE | STATE_UNKNOWN))
    };
    env.add_function("has_value", has_value.clone());
    env.add_filter("has_value", has_value.clone());
    env.add_test("has_value", has_value);

    let states = sm.clone();
    env.add_filter("states", move |id: &str| {
        let state = states.get(id).map(|state| state.state);
        state.unwrap_or_else(|| STATE_UNKNOWN.to_owned())
    });
    let states = sm.clone();
    let attribute = move |id: &str, name: &str| {
        let state = states.get(id);
        let value = state.and_then(|state| state.attributes.get(name).map(Value::from_serialize));
        value.unwrap_or_else(|| Value::from(()))
    };
    env.add_function("state_attr", attribute.clone());
    env.add_filter("state_attr", attribute);

    let is_number = |value: Value| real(&value).is_some_and(f64::is_finite);
    env.add_function("is_number", is_number);
    env.add_filter("is_number", is_number);
    env.add_test("is_number", is_number);
}

/// Whether `state` is the one that is wanted, or one of a list of them.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/template/extensions/state.py::is_state`
fn is_one_of(state: &str, wanted: &Value) -> bool {
    let is_it = |wanted: &Value| wanted.as_str() == Some(state);
    is_it(wanted)
        || (wanted.kind() == ValueKind::Seq
            && wanted
                .try_iter()
                .is_ok_and(|mut wanted| wanted.any(|wanted| is_it(&wanted))))
}

fn error(text: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidOperation, text.into())
}

/// The arguments behind a filter, by their place or by their name.
struct Given {
    by_place: Vec<Value>,
    by_name: Option<Kwargs>,
    names: &'static [&'static str],
}

impl Given {
    fn new(given: Rest<Value>, names: &'static [&'static str]) -> Result<Self, Error> {
        let mut by_place = given.0;
        let has_names = by_place.last().is_some_and(Value::is_kwargs);
        let by_name = has_names.then(|| by_place.pop()).flatten();
        let by_name = by_name.map(Kwargs::try_from).transpose()?;
        if by_place.len() > names.len() {
            return Err(error("there are too many arguments"));
        }
        if let Some(by_name) = &by_name {
            if let Some(other) = by_name.args().find(|name| !names.contains(name)) {
                return Err(error(format!("there is no argument `{other}`")));
            }
        }
        Ok(Self {
            by_place,
            by_name,
            names,
        })
    }

    /// The argument `name`, `none` as well.
    fn get(&self, name: &str) -> Option<Value> {
        let place = self.names.iter().position(|known| *known == name)?;
        self.by_place.get(place).cloned().or_else(|| {
            let by_name = self.by_name.as_ref()?;
            by_name.has(name).then(|| by_name.get(name).ok())?
        })
    }
}

/// A number, as Python tells whole ones from the others. Yes is 1, no is 0.
#[derive(Debug, Clone, Copy)]
enum Number {
    Whole(i128),
    Real(f64),
}

impl Number {
    fn of(value: &Value) -> Option<Self> {
        match value.kind() {
            ValueKind::Bool => Some(Self::Whole(i128::from(value.is_true()))),
            ValueKind::Number if value.is_integer() => {
                let whole = i128::try_from(value.clone()).ok();
                whole.map(Self::Whole).or_else(|| Self::real_of(value))
            }
            ValueKind::Number => Self::real_of(value),
            _ => None,
        }
    }

    fn real_of(value: &Value) -> Option<Self> {
        f64::try_from(value.clone()).ok().map(Self::Real)
    }

    /// The number as Python's `float`.
    fn real(self) -> f64 {
        match self {
            Self::Whole(whole) => i64::try_from(whole).map_or_else(
                |_| whole.to_string().parse().unwrap_or(f64::NAN),
                i64_to_f64,
            ),
            Self::Real(real) => real,
        }
    }

    fn compared_with(self, other: Self) -> Option<Ordering> {
        match (self, other) {
            (Self::Whole(a), Self::Whole(b)) => Some(a.cmp(&b)),
            (a, b) => a.real().partial_cmp(&b.real()),
        }
    }
}

impl From<Number> for Value {
    fn from(number: Number) -> Self {
        match number {
            Number::Whole(whole) => {
                i64::try_from(whole).map_or_else(|_| Self::from(whole), Self::from)
            }
            Number::Real(real) => Self::from(real),
        }
    }
}

/// The whole part of `real`; `None` for one that is not finite.
fn whole_part(real: f64) -> Option<i128> {
    format!("{:.0}", real.trunc()).parse().ok()
}

/// `text` as Python's `float` and `int` read it: with spaces around it, and
/// with `_` between two digits.
fn digits(text: &str) -> Option<String> {
    let text = text.trim();
    if !text.contains('_') {
        return Some(text.to_owned());
    }
    let bytes = text.as_bytes();
    let is_digit = |at: Option<usize>| {
        at.and_then(|at| bytes.get(at))
            .is_some_and(u8::is_ascii_digit)
    };
    let stands_between = |at: usize| is_digit(at.checked_sub(1)) && is_digit(Some(at + 1));
    text.match_indices('_')
        .all(|(at, _)| stands_between(at))
        .then(|| text.replace('_', ""))
}

/// Python's `float(value)`; `None` where that is an error.
fn real(value: &Value) -> Option<f64> {
    value.as_str().map_or_else(
        || Number::of(value).map(Number::real),
        |text| digits(text)?.parse().ok(),
    )
}

/// What `value`, which is no number, becomes instead: the default as it is,
/// which need not be a number either.
///
/// # Upstream: `homeassistant/helpers/template/helpers.py::raise_no_default`
fn default_for(filter: &str, value: &Value, given: &Given) -> Answer {
    // What is not there at all has no default: `[] | first | float(0)`.
    if value.is_undefined() {
        return Err(Error::new(ErrorKind::UndefinedError, filter.to_owned()));
    }
    given.get("default").ok_or_else(|| {
        error(format!(
            "`{filter}` got a {} that is no number, and no default",
            value.kind()
        ))
    })
}

/// # Upstream: `homeassistant/helpers/template/extensions/type_cast.py::forgiving_float`
fn float(value: &Value, given: &Given) -> Answer {
    real(value).map_or_else(
        || default_for("float", value, given),
        |real| Ok(Value::from(real)),
    )
}

/// # Upstream: `homeassistant/helpers/template/extensions/type_cast.py::forgiving_int`
fn int(value: &Value, given: &Given) -> Answer {
    let whole = value.as_str().map_or_else(
        || match Number::of(value)? {
            Number::Whole(whole) => Some(whole),
            Number::Real(real) => whole_part(real),
        },
        |text| {
            let whole = digits(text)?.parse().ok();
            whole.or_else(|| real(value).and_then(whole_part))
        },
    );
    whole.map_or_else(
        || default_for("int", value, given),
        |whole| Ok(Number::Whole(whole).into()),
    )
}

/// # Upstream: `homeassistant/helpers/template/extensions/math.py::forgiving_round`
fn round(value: &Value, given: &Given) -> Answer {
    let places = given.get("precision").unwrap_or_else(|| Value::from(0));
    let places = Number::of(&places).ok_or_else(|| error("`round` needs a number of places"))?;
    let Number::Whole(places) = places else {
        return Err(error("`round` needs a whole number of places"));
    };
    let method = given.get("method");
    let method = method.as_ref().and_then(Value::as_str).unwrap_or("common");
    let Some(real) = real(value) else {
        return default_for("round", value, given);
    };
    let places = i32::try_from(places.clamp(-400, 400)).unwrap_or(0);
    let shift = 10_f64.powi(places);
    let rounded = match method {
        "ceil" => (real * shift).ceil() / shift,
        "floor" => (real * shift).floor() / shift,
        "half" => (real * 2.0).round_ties_even() / 2.0,
        _ => half_to_even(real, places),
    };
    if places != 0 {
        return Ok(Value::from(rounded));
    }
    whole_part(rounded).map_or_else(
        || default_for("round", value, given),
        |whole| Ok(Number::Whole(whole).into()),
    )
}

/// Python's `round`: to the nearest, and from the middle to the even one.
/// What counts is the number itself, not its digits: 2.675 is a little less.
fn half_to_even(real: f64, places: i32) -> f64 {
    if !real.is_finite() {
        return real;
    }
    if let Ok(places) = usize::try_from(places) {
        return format!("{real:.places$}").parse().unwrap_or(real);
    }
    let shift = 10_f64.powi(places.saturating_neg());
    if shift.is_finite() {
        (real / shift).round_ties_even() * shift
    } else {
        0.0
    }
}

/// Whether all letters in the text of `value` are as `belongs` says, and
/// whether there is one.
fn is_all(value: &Value, belongs: fn(char) -> bool) -> bool {
    let text = value.to_string();
    let mut letters = text
        .chars()
        .filter(|c| c.is_lowercase() || c.is_uppercase())
        .peekable();
    letters.peek().is_some() && letters.all(belongs)
}

fn absolute(value: &Value) -> Answer {
    match Number::of(value) {
        Some(Number::Whole(whole)) => Ok(Number::Whole(whole.saturating_abs()).into()),
        Some(Number::Real(real)) => Ok(Value::from(real.abs())),
        None => Err(no_number(value)),
    }
}

/// The value itself is in none of these errors: they end in the log, and it is
/// what an entity has said.
fn no_number(value: &Value) -> Error {
    error(format!("a {} is no number", value.kind()))
}

/// Why two values do not go together.
fn apart(operator: &str, left: &Value, right: &Value) -> Error {
    error(format!(
        "`{operator}` does not go between a {} and a {}",
        left.kind(),
        right.kind()
    ))
}

/// Which of two values comes first: numbers with numbers, texts with texts
/// and lists with lists. `None` if neither does, as for `nan`.
fn order(operator: &str, left: &Value, right: &Value) -> Result<Option<Ordering>, Error> {
    if let (Some(a), Some(b)) = (Number::of(left), Number::of(right)) {
        return Ok(a.compared_with(b));
    }
    if let (Some(a), Some(b)) = (left.as_str(), right.as_str()) {
        return Ok(Some(a.cmp(b)));
    }
    if left.kind() != ValueKind::Seq || right.kind() != ValueKind::Seq {
        return Err(apart(operator, left, right));
    }
    let (mut left, mut right) = (left.try_iter()?, right.try_iter()?);
    loop {
        match (left.next(), right.next()) {
            (Some(a), Some(b)) if is_equal(&a, &b) => {}
            (Some(a), Some(b)) => return order(operator, &a, &b),
            (a, b) => return Ok(Some(a.is_some().cmp(&b.is_some()))),
        }
    }
}

fn is_equal(left: &Value, right: &Value) -> bool {
    if let (Some(a), Some(b)) = (Number::of(left), Number::of(right)) {
        return a.compared_with(b) == Some(Ordering::Equal);
    }
    if left.kind() != ValueKind::Seq || right.kind() != ValueKind::Seq {
        return left.kind() == right.kind() && left == right;
    }
    let (Ok(mut left), Ok(mut right)) = (left.try_iter(), right.try_iter()) else {
        return false;
    };
    loop {
        match (left.next(), right.next()) {
            (Some(a), Some(b)) if is_equal(&a, &b) => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}

/// Whether `value` has things in it that can be gone through. A name that
/// nobody has set has none, which is no error.
fn is_iterable(value: &Value) -> bool {
    !matches!(
        value.kind(),
        ValueKind::None | ValueKind::Bool | ValueKind::Number
    ) && value.try_iter().is_ok()
}

fn is_in(left: &Value, right: &Value) -> Result<bool, Error> {
    if let Some(text) = right.as_str() {
        let part = left.as_str().ok_or_else(|| apart("in", left, right))?;
        return Ok(text.contains(part));
    }
    if !is_iterable(right) {
        return Err(apart("in", left, right));
    }
    Ok(right.try_iter()?.any(|item| is_equal(left, &item)))
}

fn holds(left: &Value, operator: &str, right: &Value) -> Result<bool, Error> {
    let order = || order(operator, left, right);
    Ok(match operator {
        "==" => is_equal(left, right),
        "!=" => !is_equal(left, right),
        "in" => is_in(left, right)?,
        "not in" => !is_in(left, right)?,
        "<" => order()? == Some(Ordering::Less),
        ">" => order()? == Some(Ordering::Greater),
        "<=" => matches!(order()?, Some(Ordering::Less | Ordering::Equal)),
        ">=" => matches!(order()?, Some(Ordering::Greater | Ordering::Equal)),
        _ => return Err(error(format!("there is no operator `{operator}`"))),
    })
}

/// `1 < x < 5` as `[1, '<', x, '<', 5]`: from the left, as long as it holds.
fn compare(parts: &[Value]) -> Result<bool, Error> {
    let [first, rest @ ..] = parts else {
        return Err(error("there is nothing to compare"));
    };
    let mut left = first;
    for step in rest.chunks_exact(2) {
        if !holds(left, step[0].as_str().unwrap_or_default(), &step[1])? {
            return Ok(false);
        }
        left = &step[1];
    }
    Ok(true)
}

/// `a / b * c` as `[a, '/', b, '*', c]`: from the left.
fn in_turn(parts: &[Value], step: fn(&Value, &str, &Value) -> Answer) -> Answer {
    let [first, rest @ ..] = parts else {
        return Err(error("there is nothing to calculate with"));
    };
    rest.chunks_exact(2).try_fold(first.clone(), |left, next| {
        step(&left, next[0].as_str().unwrap_or_default(), &next[1])
    })
}

fn too_large() -> Error {
    error("the number is too large")
}

/// `signs` times `-` in front of `value`.
fn minus(signs: u32, value: &Value) -> Answer {
    let number = Number::of(value).ok_or_else(|| no_number(value))?;
    let number = match number {
        number if signs % 2 == 0 => number,
        Number::Whole(whole) => Number::Whole(whole.checked_neg().ok_or_else(too_large)?),
        Number::Real(real) => Number::Real(-real),
    };
    Ok(number.into())
}

/// Numbers are added, texts and lists are put together.
fn added(left: &Value, operator: &str, right: &Value) -> Answer {
    if let (Some(a), Some(b)) = (Number::of(left), Number::of(right)) {
        let sum = match (operator, a, b) {
            ("+", Number::Whole(a), Number::Whole(b)) => a.checked_add(b).map(Number::Whole),
            (_, Number::Whole(a), Number::Whole(b)) => a.checked_sub(b).map(Number::Whole),
            ("+", a, b) => Some(Number::Real(a.real() + b.real())),
            (_, a, b) => Some(Number::Real(a.real() - b.real())),
        };
        return sum.map(Value::from).ok_or_else(too_large);
    }
    if operator != "+" {
        return Err(apart(operator, left, right));
    }
    if let (Some(a), Some(b)) = (left.as_str(), right.as_str()) {
        return Ok(Value::from(format!("{a}{b}")));
    }
    if left.kind() != ValueKind::Seq || right.kind() != ValueKind::Seq {
        return Err(apart(operator, left, right));
    }
    Ok(left.try_iter()?.chain(right.try_iter()?).collect())
}

/// Numbers are multiplied and divided, and a text or a list can be repeated.
fn multiplied(left: &Value, operator: &str, right: &Value) -> Answer {
    let (Some(a), Some(b)) = (Number::of(left), Number::of(right)) else {
        let repeated = repeated(left, right).or_else(|| repeated(right, left));
        return repeated
            .filter(|_| operator == "*")
            .ok_or_else(|| apart(operator, left, right));
    };
    if operator != "*" && b.compared_with(Number::Whole(0)) == Some(Ordering::Equal) {
        return Err(error("a number cannot be divided by 0"));
    }
    let product = match (operator, a, b) {
        ("*", Number::Whole(a), Number::Whole(b)) => {
            Number::Whole(a.checked_mul(b).ok_or_else(too_large)?)
        }
        ("*", a, b) => Number::Real(a.real() * b.real()),
        // The result has the sign of `b`, also for the rest: -7 // 2 is -4.
        ("//", Number::Whole(a), Number::Whole(b)) => {
            let whole = a.checked_div(b).ok_or_else(too_large)?;
            let is_less = a % b != 0 && (a < 0) != (b < 0);
            Number::Whole(whole - i128::from(is_less))
        }
        ("%", Number::Whole(a), Number::Whole(b)) => {
            let rest = a.checked_rem(b).ok_or_else(too_large)?;
            let is_other = rest != 0 && (rest < 0) != (b < 0);
            Number::Whole(if is_other { rest + b } else { rest })
        }
        ("//", a, b) => Number::Real((a.real() / b.real()).floor()),
        ("%", a, b) => {
            let (rest, b) = (a.real() % b.real(), b.real());
            let is_other = rest.abs() > 0.0 && (rest < 0.0) != (b < 0.0);
            Number::Real(if is_other { rest + b } else { rest })
        }
        (_, a, b) => Number::Real(a.real() / b.real()),
    };
    Ok(product.into())
}

/// `left ** right`.
fn raised(left: &Value, operator: &str, right: &Value) -> Answer {
    let (Some(a), Some(b)) = (Number::of(left), Number::of(right)) else {
        return Err(apart(operator, left, right));
    };
    if let (Number::Whole(a), Number::Whole(b)) = (a, b) {
        if let Ok(times) = u32::try_from(b) {
            let raised = a.checked_pow(times).ok_or_else(too_large)?;
            return Ok(Number::Whole(raised).into());
        }
    }
    let (a, b) = (a.real(), b.real());
    let raised = a.powf(b);
    if a.is_finite() && b.is_finite() && !raised.is_finite() {
        return Err(too_large());
    }
    Ok(Value::from(raised))
}

/// A text or a list as often as `times` says, up to a length nobody writes
/// out.
fn repeated(value: &Value, times: &Value) -> Option<Value> {
    const LONGEST: usize = 10_000;
    let Some(Number::Whole(times)) = Number::of(times) else {
        return None;
    };
    let times = usize::try_from(times.max(0)).ok()?;
    let is_short = |length: usize| length.checked_mul(times).is_some_and(|n| n <= LONGEST);
    if let Some(text) = value.as_str() {
        return is_short(text.len()).then(|| Value::from(text.repeat(times)));
    }
    if value.kind() != ValueKind::Seq {
        return None;
    }
    let list: Vec<Value> = value.try_iter().ok()?.collect();
    if list.is_empty() || times == 0 {
        return Some(Value::from(Vec::<Value>::new()));
    }
    is_short(list.len()).then(|| Value::from(vec![list; times].concat()))
}

/// The things in `value`, or an error if it has none.
fn items(value: &Value) -> Result<Vec<Value>, Error> {
    if !is_iterable(value) {
        return Err(error(format!("there is nothing in a {}", value.kind())));
    }
    Ok(value.try_iter()?.collect())
}

fn sum(value: &Value) -> Answer {
    let mut items = items(value)?.into_iter();
    items.try_fold(Value::from(0), |sum, item| added(&sum, "+", &item))
}

/// `item` as it is put in order: texts without regard to upper case.
fn sorted_by(item: &Value) -> Value {
    item.as_str()
        .map_or_else(|| item.clone(), |text| Value::from(text.to_lowercase()))
}

/// The smallest or the largest of the things in `value`, the first of equals.
fn most(value: &Value, wanted: Ordering) -> Answer {
    let mut most: Option<Value> = None;
    for item in items(value)? {
        let is_more = match &most {
            None => true,
            Some(most) => order("<", &sorted_by(&item), &sorted_by(most))? == Some(wanted),
        };
        if is_more {
            most = Some(item);
        }
    }
    Ok(most.unwrap_or(Value::UNDEFINED))
}

fn sort(value: &Value, given: &Given) -> Answer {
    let is_reverse = given
        .get("reverse")
        .is_some_and(|reverse| reverse.is_true());
    let first = if is_reverse {
        Ordering::Greater
    } else {
        Ordering::Less
    };
    let items = items(value)?.into_iter();
    let items = items.map(|item| (sorted_by(&item), item)).collect();
    let is_before =
        |a: &(Value, Value), b: &(Value, Value)| Ok(order("<", &a.0, &b.0)? == Some(first));
    let sorted = in_order(items, &is_before)?;
    Ok(sorted.into_iter().map(|(_, item)| item).collect())
}

/// `items` in the order in which one `is_before` another, those that are alike
/// as they stood. The first error ends it.
///
/// The sort of the standard library is not for this: it takes an answer that
/// does not fit the others, as there is for `nan` and behind an error, for a
/// mistake in the program and panics.
fn in_order<T>(
    mut items: Vec<T>,
    is_before: &impl Fn(&T, &T) -> Result<bool, Error>,
) -> Result<Vec<T>, Error> {
    if items.len() < 2 {
        return Ok(items);
    }
    let right = items.split_off(items.len() / 2);
    let mut all = Vec::with_capacity(items.len() + right.len());
    let mut left = in_order(items, is_before)?.into_iter().peekable();
    let mut right = in_order(right, is_before)?.into_iter().peekable();
    while let (Some(a), Some(b)) = (left.peek(), right.peek()) {
        let next = if is_before(b, a)? {
            right.next()
        } else {
            left.next()
        };
        all.extend(next);
    }
    all.extend(left);
    all.extend(right);
    Ok(all)
}
