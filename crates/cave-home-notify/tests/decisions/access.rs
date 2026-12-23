// SPDX-License-Identifier: Apache-2.0
//! Who may read and write.

use cave_home_notify::{Access, Who};

#[test]
fn a_topic_is_open_only_to_those_who_are_let_in() {
    let mut access = Access::default();
    access.open("doorbell", Who::named(["anna"]), Who::named(["gate"]));
    assert!(access.may_read("doorbell", Some("anna")));
    assert!(!access.may_write("doorbell", Some("anna")));
    assert!(access.may_write("doorbell", Some("gate")));
    assert!(!access.may_read("doorbell", Some("gate")));
    assert!(!access.may_read("doorbell", None));
    assert!(!access.may_write("doorbell", None));
}

#[test]
fn a_topic_that_does_not_exist_is_closed() {
    let access = Access::default();
    assert!(!access.may_read("cellar", Some("anna")));
    assert!(!access.may_write("cellar", None));
}

#[test]
fn everybody_needs_no_account() {
    let mut access = Access::default();
    access.open("weather", Who::everybody(), Who::default());
    assert!(access.may_read("weather", None));
    assert!(access.may_read("weather", Some("anna")));
    assert!(!access.may_write("weather", Some("anna")));
    assert_eq!(access.topics().collect::<Vec<_>>(), ["weather"]);
}
