// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! Template environment — port of `homeassistant/helpers/template/__init__.py`.
//!
//! Uses [`minijinja`] (Rust crate) as the Jinja2-class engine and
//! registers the HA-flavoured globals/filters listed in
//! `register` in its modules.
//!
//! # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/template/__init__.py`

mod dates;
mod lists;
mod numbers;
pub(crate) mod operators;
pub(crate) mod pieces;
pub mod places;
mod python;
pub(crate) mod seen;
pub(crate) mod states;
mod strftime;
mod text;
mod times;
pub(crate) mod value;
mod work;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock, Weak};

use minijinja::value::{Rest, Value as JinjaValue};
use minijinja::{Environment, Error as JinjaError, ErrorKind as JinjaErrorKind};
use serde_json::Value;
use time::OffsetDateTime;

use crate::clock::Clock;
use crate::error::{HassError, HassResult};
use crate::state::StateMachine;

pub(crate) use dates::{Span, Stamp, clock_time};
pub(crate) use lists::boolean;
use python::{Answer, Given};
pub(crate) use text::METHODS;

/// The variables of a template, by their names.
pub(crate) type Variables = BTreeMap<String, JinjaValue>;

/// The most text a template gives (`MAX_TEMPLATE_OUTPUT`).
const LONGEST: usize = 256 * 1024;

/// Registers `answer` as a function and as a filter: the first argument is the
/// value in front of the filter, and `names` are those of the others.
fn both(
    env: &mut Environment<'static>,
    name: &'static str,
    names: &'static [&'static str],
    answer: impl Fn(&JinjaValue, &Given) -> Answer + Clone + Send + Sync + 'static,
) {
    let filter = answer.clone();
    env.add_filter(name, move |value: JinjaValue, given: Rest<JinjaValue>| {
        work::goes_through_all(&value)?;
        filter(&value, &Given::new(given, names)?)
    });
    env.add_function(name, move |value: JinjaValue, given: Rest<JinjaValue>| {
        work::goes_through_all(&value)?;
        answer(&value, &Given::new(given, names)?)
    });
}

/// What the templates of a home are run with. A home has one of these for all
/// of them ([`StateMachine::templates`]).
pub(crate) struct Templates {
    /// With the states and the time of the home.
    whole: OnceLock<Environment<'static>>,
    /// Without them, for a template that is asked before there is a run.
    limited: OnceLock<Environment<'static>>,
}

impl std::fmt::Debug for Templates {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Templates").finish_non_exhaustive()
    }
}

impl Templates {
    pub(crate) const fn new() -> Self {
        Self {
            whole: OnceLock::new(),
            limited: OnceLock::new(),
        }
    }

    fn get(&self, home: &Arc<StateMachine>, is_limited: bool) -> &Environment<'static> {
        let place = if is_limited {
            &self.limited
        } else {
            &self.whole
        };
        place.get_or_init(|| environment(&Arc::downgrade(home), is_limited))
    }
}

/// The functions that need the home, which a limited template does not have.
pub(crate) const OF_THE_HOME: [&str; 25] = [
    "area_devices",
    "area_entities",
    "area_id",
    "area_name",
    "areas",
    "device_attr",
    "device_entities",
    "device_id",
    "device_name",
    "expand",
    "has_value",
    "is_device_attr",
    "is_state",
    "is_state_attr",
    "now",
    "relative_time",
    "state_attr",
    "states",
    "time_since",
    "time_until",
    "today_at",
    "utcnow",
    "as_local",
    "timestamp_local",
    "timestamp_custom",
];

fn environment(home: &Weak<StateMachine>, is_limited: bool) -> Environment<'static> {
    let mut env = Environment::new();
    env.set_fuel(Some(work::STEPS));
    env.set_formatter(|out, _, value| {
        out.write_str(&value::printed(value))
            .map_err(JinjaError::from)
    });
    env.set_unknown_method_callback(|_, value, name, args| text::method(value, name, args));
    python::register(&mut env);
    numbers::register(&mut env);
    lists::register(&mut env);
    times::register(&mut env, home);
    states::register(&mut env, home);
    places::register(&mut env, home);
    if is_limited {
        // Those by the clock alone are there in Home Assistant as well.
        let is_there =
            |name: &&str| !matches!(*name, "as_local" | "timestamp_local" | "timestamp_custom");
        for name in OF_THE_HOME.into_iter().filter(is_there) {
            env.remove_global(name);
            env.remove_filter(name);
            env.remove_test(name);
        }
    }
    env
}

/// Wrapper around a `minijinja` template string, paired with a state
/// machine for global lookups.
///
/// # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/template/__init__.py::Template`
pub struct Template {
    src: String,
    /// Whether it gets along without the home.
    is_limited: bool,
    /// Held for callers that need to inspect the bound state machine
    /// (e.g. the engine when re-binding the template at run time).
    state_machine: Arc<StateMachine>,
}

impl Template {
    /// Reference to the bound state machine.
    #[must_use]
    pub const fn state_machine(&self) -> &Arc<StateMachine> {
        &self.state_machine
    }
}

impl std::fmt::Debug for Template {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Template")
            .field("src", &self.src)
            .finish_non_exhaustive()
    }
}

impl Template {
    /// Build a new template from `src` against the given state machine.
    ///
    /// # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/template/__init__.py::Template.__init__`
    pub fn new(src: impl Into<String>, state_machine: Arc<StateMachine>) -> Self {
        Self {
            src: src.into(),
            is_limited: false,
            state_machine,
        }
    }

    /// The same for one that knows neither the states nor the time: it is
    /// asked once, before anything happens.
    pub(crate) fn limited(src: impl Into<String>, state_machine: Arc<StateMachine>) -> Self {
        Self {
            is_limited: true,
            ..Self::new(src, state_machine)
        }
    }

    /// Render the template and return the result string.
    ///
    /// `variables` is merged into the global scope under each key.
    ///
    /// # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/template/__init__.py::Template.async_render`
    pub fn render(&self, variables: &Value) -> HassResult<String> {
        self.print(JinjaValue::from_serialize(variables))
    }

    /// The value the template gives: a number for `{{ 5 }}`, a list for
    /// `{{ [1, 2] }}`, and a text for everything that is no value of Python.
    pub fn render_value(&self, variables: &Value) -> HassResult<Value> {
        let text = self.render(variables)?;
        Ok(value::parsed(text.trim()))
    }

    /// The text the template gives with these variables, without the spaces
    /// around it.
    pub(crate) fn text(&self, variables: &Variables) -> HassResult<String> {
        let text = self.print(JinjaValue::from_serialize(variables))?;
        Ok(text.trim().to_owned())
    }

    /// The value in the text the template gives.
    pub(crate) fn value(&self, variables: &Variables) -> HassResult<Value> {
        self.text(variables).map(|text| value::parsed(&text))
    }

    fn print(&self, variables: JinjaValue) -> HassResult<String> {
        let written = operators::write(&self.src).ok_or_else(|| {
            HassError::TemplateError("too many brackets stand inside one another".into())
        })?;
        let env = self.state_machine.templates();
        let env = env.get(&self.state_machine, self.is_limited);
        work::begin();
        let text = env
            .template_from_str(&written.template)
            .and_then(|template| template.render(variables))
            .and_then(|text| work::goes_through(0).map(|()| text))
            .map_err(|e| HassError::TemplateError(e.to_string()))?;
        if text.len() > LONGEST {
            let long = "the template gives more text than there is room for";
            return Err(HassError::TemplateError(long.into()));
        }
        Ok(text)
    }

    /// Render returning the result coerced to a boolean — used by the
    /// `template` trigger. True are `true`, `yes`, `on`, `enable` and every
    /// number but 0. (The `template` condition takes `true` alone.)
    ///
    /// # Upstream: `home-assistant/core@456202325ac4:homeassistant/helpers/template/__init__.py::result_as_boolean`
    pub fn render_bool(&self, variables: &Value) -> HassResult<bool> {
        self.render(variables).map(|rendered| is_yes(&rendered))
    }
}

/// Whether what a template rendered is a yes ([`Template::render_bool`]).
pub(crate) fn is_yes(rendered: &str) -> bool {
    let lower = rendered.trim().to_ascii_lowercase();
    is_number_but_zero(&lower) || matches!(lower.as_str(), "true" | "yes" | "on" | "enable")
}

/// Whether `text` is a number other than 0 that is written the plain way:
/// digits, with a sign and a point. `04` and `1e3` are texts for a trigger.
fn is_number_but_zero(text: &str) -> bool {
    value::is_plain_number(text) && text.parse::<f64>().is_ok_and(|n| n.abs() > 0.0)
}

/// `value` with everything that is a template in it replaced by the value it
/// gives, in the names of its fields as well.
///
/// # Upstream: `homeassistant/helpers/template/__init__.py::render_complex`
pub(crate) fn filled_in(
    value: &Value,
    home: &Arc<StateMachine>,
    variables: &Variables,
) -> HassResult<Value> {
    filled(value, &|text| {
        Template::new(text, home.clone()).value(variables)
    })
}

/// [`filled_in`] with templates that know neither the states nor the time.
pub(crate) fn filled_in_before(
    value: &Value,
    home: &Arc<StateMachine>,
    variables: &Variables,
) -> HassResult<Value> {
    filled(value, &|text| {
        Template::limited(text, home.clone()).value(variables)
    })
}

/// The point in time that is written in `text`. One without a zone is that of
/// the home.
pub(crate) fn moment_in(text: &str, clock: &Clock) -> Option<OffsetDateTime> {
    dates::stamp_in(text, clock).map(|stamp| stamp.moment())
}

fn filled(value: &Value, ask: &dyn Fn(&str) -> HassResult<Value>) -> HassResult<Value> {
    match value {
        Value::String(text) if value::is_template(text) => ask(text),
        Value::Array(items) => {
            let items = items.iter().map(|item| filled(item, ask));
            items.collect::<HassResult<_>>().map(Value::Array)
        }
        Value::Object(fields) => {
            let fields = fields.iter().map(|(name, item)| {
                let name = if value::is_template(name) {
                    match ask(name)? {
                        Value::String(name) => name,
                        other => value::printed(&JinjaValue::from_serialize(other)),
                    }
                } else {
                    name.clone()
                };
                Ok((name, filled(item, ask)?))
            });
            fields.collect::<HassResult<_>>().map(Value::Object)
        }
        other => Ok(other.clone()),
    }
}

/// What templates can use, for a look at one before it ever runs. The answers
/// come from the engine itself, with a home that has no states, so that they
/// are those a template gets when it runs.
pub(crate) struct Names {
    whole: Environment<'static>,
    limited: Environment<'static>,
}

impl Names {
    pub(crate) fn new() -> Self {
        // Whatever a template asks of a home that is gone is an error, and
        // not that there is no such name.
        Self {
            whole: environment(&Weak::new(), false),
            limited: environment(&Weak::new(), true),
        }
    }

    /// Whether `name` is something a limited template has as well.
    pub(crate) fn is_limited(&self, name: &str) -> bool {
        let is_defined = format!("{{{{ {name} is defined }}}}");
        let has_function = self.limited.render_str(&is_defined, ());
        has_function.is_ok_and(|answer| answer == "True") || !OF_THE_HOME.contains(&name)
    }

    /// The names `src` looks up without having set them itself, functions
    /// among them; `None` if it is not a template that can be read.
    pub(crate) fn looked_up(&self, src: &str) -> Option<BTreeSet<String>> {
        let template = self.whole.template_from_str(src).ok()?;
        Some(template.undeclared_variables(false).into_iter().collect())
    }

    /// Whether there is a function or a variable `name`.
    pub(crate) fn has(&self, name: &str) -> bool {
        self.whole
            .render_str(&format!("{{{{ {name} is defined }}}}"), ())
            .is_ok_and(|answer| answer.eq_ignore_ascii_case("true"))
    }

    pub(crate) fn has_filter(&self, name: &str) -> bool {
        self.answers(
            &format!("{{{{ none|{name} }}}}"),
            JinjaErrorKind::UnknownFilter,
        )
    }

    pub(crate) fn has_test(&self, name: &str) -> bool {
        self.answers(
            &format!("{{{{ none is {name} }}}}"),
            JinjaErrorKind::UnknownTest,
        )
    }

    /// Whether `src` ends in anything but the error `unknown`.
    fn answers(&self, src: &str, unknown: JinjaErrorKind) -> bool {
        self.whole
            .render_str(src, ())
            .err()
            .is_none_or(|err| err.kind() != unknown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event_bus::InMemoryEventBus;
    use crate::num::i64_to_f64;
    use std::collections::BTreeMap;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn machine_with(
        entity_id: &str,
        state: &str,
        attrs: Vec<(&str, Value)>,
    ) -> HassResult<Arc<StateMachine>> {
        let bus = Arc::new(InMemoryEventBus::new());
        let sm = Arc::new(StateMachine::new(bus));
        let mut a: BTreeMap<String, Value> = BTreeMap::new();
        for (k, v) in attrs {
            a.insert(k.into(), v);
        }
        sm.async_set(entity_id, state, a, false, None)?;
        Ok(sm)
    }

    /// Upstream-test: `tests/helpers/test_template.py::test_state_function`
    #[test]
    fn template_states_function() -> TestResult {
        let sm = machine_with("light.kitchen", "on", vec![])?;
        let tmpl = Template::new("{{ states('light.kitchen') }}", sm);
        assert_eq!(tmpl.render(&Value::Null)?, "on");
        Ok(())
    }

    /// Upstream-test: `tests/helpers/test_template.py::test_is_state`
    #[test]
    fn template_is_state() -> TestResult {
        let sm = machine_with("light.kitchen", "on", vec![])?;
        let tmpl = Template::new(
            "{% if is_state('light.kitchen', 'on') %}YES{% else %}NO{% endif %}",
            sm,
        );
        assert_eq!(tmpl.render(&Value::Null)?, "YES");
        Ok(())
    }

    /// Upstream-test: `tests/helpers/test_template.py::test_state_attr`
    #[test]
    fn template_state_attr() -> TestResult {
        let sm = machine_with(
            "light.kitchen",
            "on",
            vec![("brightness", Value::from(200))],
        )?;
        let tmpl = Template::new("{{ state_attr('light.kitchen', 'brightness') }}", sm);
        assert_eq!(tmpl.render(&Value::Null)?, "200");
        Ok(())
    }

    /// Upstream-test: `tests/helpers/test_template.py::test_now`
    #[test]
    fn template_now_is_what_the_clock_of_the_home_shows() -> TestResult {
        let sm = machine_with("light.kitchen", "on", vec![])?;
        let now = sm.clock().now();
        let tmpl = Template::new("{{ now().timestamp() }}", sm.clone());
        let rendered: f64 = tmpl.render(&Value::Null)?.parse()?;
        assert!((rendered - i64_to_f64(now.unix_timestamp())).abs() < 60.0);
        let offset = Template::new("{{ now().utcoffset().total_seconds() }}", sm);
        let rendered: f64 = offset.render(&Value::Null)?.parse()?;
        let expected = f64::from(now.offset().whole_seconds());
        assert!((rendered - expected).abs() < 1.0);
        Ok(())
    }

    #[test]
    fn template_render_bool() -> TestResult {
        let sm = machine_with("light.kitchen", "on", vec![])?;
        let tmpl = Template::new("{{ is_state('light.kitchen', 'on') }}", sm);
        assert!(tmpl.render_bool(&Value::Null)?);
        Ok(())
    }

    #[test]
    fn template_with_variables() -> TestResult {
        let sm = machine_with("light.kitchen", "on", vec![])?;
        let tmpl = Template::new("Hello {{ name }}", sm);
        let rendered = tmpl.render(&serde_json::json!({"name": "Grandma"}))?;
        assert_eq!(rendered, "Hello Grandma");
        Ok(())
    }

    #[test]
    fn template_state_attr_missing_renders_none() -> TestResult {
        let sm = machine_with("light.kitchen", "on", vec![])?;
        let missing_attr = Template::new(
            "{{ state_attr('light.kitchen', 'brightness') }}",
            sm.clone(),
        );
        assert_eq!(missing_attr.render(&Value::Null)?, "None");
        let missing_entity = Template::new("{{ state_attr('light.ghost', 'brightness') }}", sm);
        assert_eq!(missing_entity.render(&Value::Null)?, "None");
        Ok(())
    }

    #[test]
    fn template_numeric_filters_convert_integers_and_strings() -> TestResult {
        let sm = machine_with("sensor.temp", "21.5", vec![])?;
        let render = |src: &str| Template::new(src, sm.clone()).render(&Value::Null);
        assert_eq!(render("{{ 3 | float }}")?, "3.0");
        assert_eq!(render("{{ states('sensor.temp') | float }}")?, "21.5");
        assert_eq!(render("{{ 'x' | float(9.5) }}")?, "9.5");
        assert_eq!(render("{{ 1700000000 | as_timestamp }}")?, "1700000000.0");
        assert_eq!(
            render("{{ '1970-01-01T00:01:00Z' | as_timestamp }}")?,
            "60.0"
        );
        Ok(())
    }

    /// The greenhouse for the numeric-filter tests: how warm the soil is, the
    /// coldest night so far, how many vents are open, what grows there and
    /// when it was watered. Floats, an integer and a text, as devices that
    /// speak JSON report them.
    fn greenhouse() -> HassResult<Arc<StateMachine>> {
        machine_with(
            "climate.greenhouse",
            "heat",
            vec![
                ("soil", serde_json::json!(21.5)),
                ("coldest_night", serde_json::json!(-3.25)),
                ("open_vents", serde_json::json!(3)),
                ("plants", serde_json::json!("peppers")),
                ("watered_at", serde_json::json!(1_700_000_000.5)),
            ],
        )
    }

    /// Variables available to every numeric-filter test template.
    fn numeric_variables() -> Value {
        serde_json::json!({
            "negative": -12.75,
            "stamp": 1_710_510_600.5,
            "beyond_i64": 1e19,
            "huge_integer": u64::MAX,
            "near_max": 1e308,
        })
    }

    /// Render every `(template, expected)` pair against the greenhouse and
    /// report all mismatches together.
    fn assert_renders(cases: &[(&str, &str)]) -> TestResult {
        let sm = greenhouse()?;
        let variables = numeric_variables();
        let mut mismatches = Vec::new();
        for &(src, expected) in cases {
            match Template::new(src, sm.clone()).render(&variables) {
                Ok(rendered) if rendered == expected => {}
                Ok(rendered) => mismatches.push(format!(
                    "`{src}` rendered {rendered:?}, expected {expected:?}"
                )),
                Err(err) => mismatches.push(format!("`{src}` failed: {err}")),
            }
        }
        assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
        Ok(())
    }

    /// What `float` already returned for integers, booleans and numeric
    /// strings; accepting floats must not move any of these.
    #[test]
    fn template_float_filter_keeps_integer_and_string_results() -> TestResult {
        assert_renders(&[
            ("{{ 3 | float }}", "3.0"),
            ("{{ 0 | float }}", "0.0"),
            ("{{ (-7) | float }}", "-7.0"),
            ("{{ 3.0 | float }}", "3.0"),
            ("{{ true | float }}", "1.0"),
            ("{{ '3.7' | float }}", "3.7"),
            ("{{ '42' | float }}", "42.0"),
            ("{{ '-0.5' | float }}", "-0.5"),
            ("{{ '1e3' | float }}", "1000.0"),
            (
                "{{ state_attr('climate.greenhouse', 'open_vents') | float }}",
                "3.0",
            ),
        ])
    }

    /// A value that already is a float converts to itself.
    #[test]
    fn template_float_filter_accepts_float_values() -> TestResult {
        assert_renders(&[
            ("{{ 3.7 | float }}", "3.7"),
            ("{{ 0.1 | float }}", "0.1"),
            ("{{ (-2.5) | float }}", "-2.5"),
            ("{{ negative | float }}", "-12.75"),
            ("{{ 3.7 | float(9.5) }}", "3.7"),
            ("{{ (3.7 | float) > 3 }}", "True"),
        ])
    }

    /// A JSON float attribute read through `state_attr` is the case that
    /// silently became `0.0`.
    #[test]
    fn template_float_filter_reads_float_state_attributes() -> TestResult {
        assert_renders(&[
            (
                "{{ state_attr('climate.greenhouse', 'soil') | float }}",
                "21.5",
            ),
            (
                "{{ state_attr('climate.greenhouse', 'coldest_night') | float }}",
                "-3.25",
            ),
            (
                "{{ state_attr('climate.greenhouse', 'soil') | float(0.0) }}",
                "21.5",
            ),
            (
                "{{ state_attr('climate.greenhouse', 'soil') | float > 21 }}",
                "True",
            ),
        ])
    }

    /// Numbers that do not fit an `i64` (a float beyond its range, an
    /// integer above `i64::MAX`) are numbers all the same.
    #[test]
    fn template_float_filter_converts_numbers_outside_the_i64_range() -> TestResult {
        assert_renders(&[
            ("{{ beyond_i64 | float }}", "10000000000000000000.0"),
            ("{{ huge_integer | float }}", "18446744073709552000.0"),
        ])
    }

    /// Input that is not a number yields the default argument as it is, and
    /// is an error when none is given.
    #[test]
    fn template_float_filter_falls_back_for_non_numeric_input() -> TestResult {
        assert_renders(&[
            ("{{ 'abc' | float(9.5) }}", "9.5"),
            ("{{ 'abc' | float(2) }}", "2"),
            ("{{ 'abc' | float('none') }}", "none"),
            ("{{ 'abc' | float(none) }}", "None"),
            ("{{ '' | float(1.5) }}", "1.5"),
            ("{{ none | float(2.5) }}", "2.5"),
            ("{{ [1.5] | float(4.0) }}", "4.0"),
            ("{{ states('sensor.ghost') | float(7.0) }}", "7.0"),
            (
                "{{ state_attr('climate.greenhouse', 'plants') | float(18.5) }}",
                "18.5",
            ),
            (
                "{{ state_attr('climate.greenhouse', 'missing') | float(18.5) }}",
                "18.5",
            ),
        ])
    }

    #[test]
    fn template_number_filters_without_a_default_want_a_number() -> TestResult {
        let sm = machine_with("sensor.cellar", "71", Vec::new())?;
        for src in [
            "{{ 'abc' | float }}",
            "{{ none | float }}",
            "{{ 'abc' | int }}",
            "{{ none | int }}",
            "{{ 'abc' | round }}",
            "{{ none | round }}",
            "{{ nobody | float(1) }}",
        ] {
            let rendered = Template::new(src, sm.clone()).render(&Value::Null);
            assert!(rendered.is_err(), "{src}: {rendered:?}");
        }
        Ok(())
    }

    /// `nan` and `inf` are valid float spellings (in Rust as in Python's
    /// `float()`), so the string forms have always converted; a non-finite
    /// float value is passed through the same way instead of being
    /// replaced by the default.
    #[test]
    fn template_numeric_filters_pass_non_finite_values_through() -> TestResult {
        assert_renders(&[
            ("{{ 'nan' | float }}", "NaN"),
            ("{{ 'NaN' | float(1.0) }}", "NaN"),
            ("{{ 'inf' | float }}", "inf"),
            ("{{ '-inf' | float(1.0) }}", "-inf"),
            ("{{ 'Infinity' | float }}", "inf"),
            ("{{ 'nan' | as_timestamp }}", "NaN"),
            ("{{ 'inf' | as_timestamp }}", "inf"),
            ("{{ (near_max * 10) | float(1.0) }}", "inf"),
            ("{{ (near_max * 10) | as_timestamp }}", "inf"),
        ])
    }

    /// Every input form `as_timestamp` already converted keeps its result.
    #[test]
    fn template_as_timestamp_keeps_existing_conversions() -> TestResult {
        assert_renders(&[
            ("{{ 1700000000 | as_timestamp }}", "1700000000.0"),
            ("{{ 0 | as_timestamp }}", "0.0"),
            ("{{ (-60) | as_timestamp }}", "-60.0"),
            ("{{ '1970-01-01T00:01:00Z' | as_timestamp }}", "60.0"),
            (
                "{{ '2024-03-15T14:50:00+01:00' | as_timestamp }}",
                "1710510600.0",
            ),
            ("{{ '1700000000' | as_timestamp }}", "1700000000.0"),
            ("{{ '1.5' | as_timestamp }}", "1.5"),
            ("{{ 'not a date' | as_timestamp(5) }}", "5"),
            ("{{ none | as_timestamp(default='never') }}", "never"),
        ])
    }

    /// What is neither a date nor a number is an error, as in the release.
    #[test]
    fn template_as_timestamp_without_a_default_wants_a_date() -> TestResult {
        let sm = greenhouse()?;
        for value in ["'not a date'", "none", "[1.5]"] {
            let template = Template::new(format!("{{{{ {value} | as_timestamp }}}}"), sm.clone());
            assert!(template.render(&Value::Null).is_err(), "{value}");
        }
        Ok(())
    }

    /// A float is taken as seconds since the epoch, exactly like an
    /// integer, keeping its fractional part.
    #[test]
    fn template_as_timestamp_accepts_float_values() -> TestResult {
        assert_renders(&[
            ("{{ 1.5 | as_timestamp }}", "1.5"),
            ("{{ 1700000000.25 | as_timestamp }}", "1700000000.25"),
            ("{{ (-0.5) | as_timestamp }}", "-0.5"),
            ("{{ stamp | as_timestamp }}", "1710510600.5"),
            (
                "{{ state_attr('climate.greenhouse', 'watered_at') | as_timestamp }}",
                "1700000000.5",
            ),
            ("{{ (1.5 | as_timestamp) is defined }}", "True"),
        ])
    }

    /// `int`, `round`, `abs` and the comparison operators take floats, and
    /// `round` without places gives a whole number.
    #[test]
    fn template_builtin_numeric_filters_accept_floats() -> TestResult {
        assert_renders(&[
            ("{{ 3.7 | int }}", "3"),
            ("{{ (-3.7) | int }}", "-3"),
            ("{{ '3.7' | int }}", "3"),
            ("{{ 3.7 | round }}", "4"),
            ("{{ 3.14159 | round(2) }}", "3.14"),
            ("{{ (-3.7) | abs }}", "3.7"),
            ("{{ 3.7 > 3 }}", "True"),
            (
                "{{ state_attr('climate.greenhouse', 'soil') > 21 }}",
                "True",
            ),
            (
                "{{ state_attr('climate.greenhouse', 'soil') | round }}",
                "22",
            ),
            ("{{ state_attr('climate.greenhouse', 'soil') | int }}", "21"),
        ])
    }

    #[test]
    fn template_syntax_error_is_a_template_error() -> TestResult {
        let sm = machine_with("light.kitchen", "on", vec![])?;
        let tmpl = Template::new("{{ unclosed", sm);
        assert!(matches!(
            tmpl.render(&Value::Null),
            Err(HassError::TemplateError(_))
        ));
        Ok(())
    }
}
