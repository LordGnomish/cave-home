//! Authentication (username/password, §3.1.3.5/§3.1.3.6) and topic ACL.
//!
//! Clean-room: Mosquitto's password file uses PBKDF2/bcrypt hashes; this
//! core keeps the verification step pluggable (a stored secret compared
//! against the presented one) and focuses on the topic-based ACL, which
//! is the broker-specific authorization logic.
//!
//! # What the topic rules are about
//!
//! A rule about publishing is about the topic of a message, whether it comes in
//! a PUBLISH or is left with the broker as a Will.
//!
//! A rule about subscribing is about what a client may hear, however it asks
//! for it. It is looked at twice:
//!
//! * for a SUBSCRIBE, with the Topic Filter in the place of a topic, level by
//!   level. A filter that is not allowed is refused with Reason Code 0x87 (5.0
//!   §3.9.3);
//! * for every message, with its topic, whether it is published now, retained
//!   or a Will. A client that may not hear it is not sent it, and does not count
//!   among those it is for.
//!
//! So when `home/safe/#` is denied, a subscription to `home/safe/code` is refused.
//! One to `home/#` is granted, and brings everything but what is below
//! `home/safe`. When `home/+` is allowed and nothing else, it brings `home/door`
//! and not `home/door/battery`.
//!
//! The rules are asked with the user name of the connection that is there now. If
//! a session is continued under another one, it keeps its subscriptions, and what
//! has waited in it is sent as far as that user may hear it: a client identifier
//! alone does not give access to the messages of somebody else (5.0 §5.4.2).
//!
//! In a rule as in a subscription, a `#` or `+` at the beginning does not match a
//! topic that begins with `$` (§4.7.2).

use crate::broker::topic::topic_matches;
use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use subtle::ConstantTimeEq;

/// The operation an ACL rule governs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AclAction {
    /// To publish on a topic, or to leave a Will there.
    Publish,
    /// To hear what is published on a topic.
    Subscribe,
}

/// A single ACL rule. `username == None` matches any authenticated (or
/// anonymous) client; `action == None` matches both publish and
/// subscribe. `topic` is a Topic Filter matched against the operation's
/// topic. Rules are evaluated in order; the first match wins.
#[derive(Clone, Debug, PartialEq, Eq)]
struct AclRule {
    username: Option<String>,
    action: Option<AclAction>,
    topic: String,
    allow: bool,
}

/// Whoever knows more about single users than the rules here do, and can learn it
/// while the broker runs. It is asked first, and `None` leaves the answer to the
/// password list and the rules.
///
/// It is asked while everybody else waits, like a
/// [`BrokerHook`](crate::broker::hooks::BrokerHook), and must not call the broker.
pub trait Rights: Send + Sync {
    /// Whether `password` is the one of `username`.
    fn signs_in(&self, username: &str, password: &[u8]) -> Option<bool>;

    /// Whether `username` may say `payload` on `topic`, now or as a Will.
    fn may_say(&self, username: Option<&str>, topic: &str, payload: &[u8]) -> Option<bool>;

    /// Whether `username` may hear what is said on `topic`, which is a Topic Filter
    /// when it subscribes.
    fn may_hear(&self, username: Option<&str>, topic: &str) -> Option<bool>;

    /// Whether `username` shares its password with nobody. Then nobody else takes over
    /// its connections, nor it those of others.
    fn is_alone(&self, _username: &str) -> bool {
        false
    }

    /// Whether nobody but `username` says anything on its topics from now on. What
    /// others have left there is forgotten then. This is asked when it connects, and
    /// true once.
    fn begins(&self, _username: &str) -> bool {
        false
    }
}

/// The one that is asked, if there is one.
#[derive(Default)]
struct Asked(Option<Arc<dyn Rights>>);

impl fmt::Debug for Asked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() { "Some" } else { "None" })
    }
}

/// Username/password verification plus an ordered topic ACL.
#[derive(Debug, Default)]
pub struct Authenticator {
    asked: Asked,
    credentials: HashMap<String, Vec<u8>>,
    allow_anonymous: bool,
    default_allow: bool,
    rules: Vec<AclRule>,
}

impl Authenticator {
    /// Have `rights` asked before everything that is set here.
    pub fn ask(&mut self, rights: Arc<dyn Rights>) {
        self.asked = Asked(Some(rights));
    }

    pub const fn set_anonymous(&mut self, allow: bool) {
        self.allow_anonymous = allow;
    }

    /// Default verdict when no ACL rule matches (Mosquitto's default is
    /// deny; set `true` for an allow-by-default broker).
    pub const fn set_default_allow(&mut self, allow: bool) {
        self.default_allow = allow;
    }

    pub fn add_user(&mut self, username: &str, password: &[u8]) {
        self.credentials
            .insert(username.to_owned(), password.to_vec());
    }

    pub fn allow(&mut self, username: &str, action: AclAction, topic: &str) {
        self.push_rule(Some(username), Some(action), topic, true);
    }

    pub fn deny(&mut self, username: &str, action: AclAction, topic: &str) {
        self.push_rule(Some(username), Some(action), topic, false);
    }

    pub fn allow_any(&mut self, action: AclAction, topic: &str) {
        self.push_rule(None, Some(action), topic, true);
    }

    fn push_rule(
        &mut self,
        username: Option<&str>,
        action: Option<AclAction>,
        topic: &str,
        allow: bool,
    ) {
        self.rules.push(AclRule {
            username: username.map(ToOwned::to_owned),
            action,
            topic: topic.to_owned(),
            allow,
        });
    }

    /// §3.1.3.5/§3.1.3.6 — verify the presented credentials. An absent
    /// username is anonymous and permitted only when anonymous access is
    /// enabled.
    #[must_use]
    pub fn authenticate(&self, username: Option<&str>, password: Option<&[u8]>) -> bool {
        if let (Some(rights), Some(user)) = (&self.asked.0, username) {
            if let Some(is_right) = rights.signs_in(user, password.unwrap_or_default()) {
                return is_right;
            }
        }
        username.map_or(self.allow_anonymous, |user| {
            self.credentials
                .get(user)
                .zip(password)
                .is_some_and(|(stored, password)| is_same(stored, password))
        })
    }

    /// Decide whether `username` may perform `action` on `topic`. The
    /// first rule whose username, action and topic filter all match
    /// determines the verdict; otherwise the default applies.
    #[must_use]
    pub fn authorize(&self, username: Option<&str>, action: AclAction, topic: &str) -> bool {
        let asked = self.asked.0.as_ref();
        let answer = asked.and_then(|rights| match action {
            AclAction::Publish => rights.may_say(username, topic, &[]),
            AclAction::Subscribe => rights.may_hear(username, topic),
        });
        answer.unwrap_or_else(|| self.go_by_the_rules(username, action, topic))
    }

    /// Whether `username` may say `payload` on `topic`.
    #[must_use]
    pub fn may_say(&self, username: Option<&str>, topic: &str, payload: &[u8]) -> bool {
        let asked = self.asked.0.as_ref();
        let answer = asked.and_then(|rights| rights.may_say(username, topic, payload));
        answer.unwrap_or_else(|| self.go_by_the_rules(username, AclAction::Publish, topic))
    }

    /// Whether `username` shares its password with nobody ([`Rights::is_alone`]).
    pub(super) fn is_alone(&self, username: &str) -> bool {
        let asked = self.asked.0.as_ref();
        asked.is_some_and(|rights| rights.is_alone(username))
    }

    /// Whether what others have left for `username` is to be forgotten
    /// ([`Rights::begins`]).
    pub(super) fn begins(&self, username: Option<&str>) -> bool {
        let asked = self.asked.0.as_ref().zip(username);
        asked.is_some_and(|(rights, username)| rights.begins(username))
    }

    fn go_by_the_rules(&self, username: Option<&str>, action: AclAction, topic: &str) -> bool {
        for rule in &self.rules {
            let user_ok = rule
                .username
                .as_deref()
                .is_none_or(|user| Some(user) == username);
            let action_ok = rule.action.is_none_or(|a| a == action);
            if user_ok && action_ok && topic_matches(&rule.topic, topic) {
                return rule.allow;
            }
        }
        self.default_allow
    }
}

/// Whether two passwords are the same, in a time that says nothing about how much of
/// them is.
fn is_same(one: &[u8], other: &[u8]) -> bool {
    one.ct_eq(other).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn authn() -> Authenticator {
        let mut a = Authenticator::default();
        a.set_anonymous(false);
        a.add_user("admin", b"s3cret");
        a
    }

    #[test]
    fn a_password_is_right_in_full_or_not_at_all() {
        let a = authn();
        for wrong in ["", "s", "s3cre", "s3creT", "S3cret", "s3cret ", "x3cret"] {
            assert!(
                !a.authenticate(Some("admin"), Some(wrong.as_bytes())),
                "{wrong}"
            );
        }
        assert!(!a.authenticate(Some("admin"), None));
        assert!(a.authenticate(Some("admin"), Some(b"s3cret")));
    }

    #[test]
    fn known_credentials_authenticate() {
        let a = authn();
        assert!(a.authenticate(Some("admin"), Some(b"s3cret")));
        assert!(!a.authenticate(Some("admin"), Some(b"wrong")));
        assert!(!a.authenticate(Some("ghost"), Some(b"x")));
        // Anonymous rejected when disabled.
        assert!(!a.authenticate(None, None));
    }

    #[test]
    fn anonymous_allowed_when_enabled() {
        let mut a = Authenticator::default();
        a.set_anonymous(true);
        assert!(a.authenticate(None, None));
    }

    #[test]
    fn default_deny_with_a_scoped_allow() {
        let mut a = authn();
        a.set_default_allow(false);
        a.allow("admin", AclAction::Publish, "home/#");
        // The allow grants the in-scope topic; the default-deny blocks an
        // out-of-scope topic and an action with no matching allow rule.
        assert!(a.authorize(Some("admin"), AclAction::Publish, "home/loft/temp"));
        assert!(!a.authorize(Some("admin"), AclAction::Publish, "factory/line1"));
        assert!(!a.authorize(Some("admin"), AclAction::Subscribe, "home/loft/temp"));
    }

    #[test]
    fn deny_rule_overrides_when_listed_first() {
        let mut a = authn();
        a.set_default_allow(true);
        a.deny("admin", AclAction::Publish, "home/secret/#");
        assert!(!a.authorize(Some("admin"), AclAction::Publish, "home/secret/code"));
        assert!(a.authorize(Some("admin"), AclAction::Publish, "home/loft/temp"));
    }

    #[test]
    fn wildcard_username_rule_matches_any_user() {
        let mut a = Authenticator::default();
        a.set_anonymous(true);
        a.set_default_allow(false);
        a.allow_any(AclAction::Subscribe, "public/#");
        assert!(a.authorize(None, AclAction::Subscribe, "public/news"));
        assert!(!a.authorize(None, AclAction::Subscribe, "private/news"));
    }

    /// Knows bob, who speaks about himself, and nobody else.
    struct Bob;

    impl Rights for Bob {
        fn signs_in(&self, username: &str, password: &[u8]) -> Option<bool> {
            (username == "bob").then(|| password == b"hello")
        }

        fn may_say(&self, username: Option<&str>, topic: &str, payload: &[u8]) -> Option<bool> {
            (username == Some("bob")).then(|| topic == "bob" && payload != b"no")
        }

        fn may_hear(&self, username: Option<&str>, topic: &str) -> Option<bool> {
            (username == Some("bob")).then(|| topic == "bob/#")
        }
    }

    #[test]
    fn whoever_knows_more_about_a_user_is_asked_first() {
        let mut a = authn();
        a.set_default_allow(false);
        a.add_user("bob", b"from the list");
        a.allow_any(AclAction::Publish, "#");
        a.ask(Arc::new(Bob));
        assert!(a.authenticate(Some("bob"), Some(b"hello")));
        assert!(!a.authenticate(Some("bob"), Some(b"from the list")));
        assert!(!a.authenticate(Some("bob"), None));
        assert!(a.may_say(Some("bob"), "bob", b"yes"));
        assert!(!a.may_say(Some("bob"), "bob", b"no"));
        assert!(!a.may_say(Some("bob"), "admin", b"yes"));
        assert!(a.authorize(Some("bob"), AclAction::Subscribe, "bob/#"));
        assert!(!a.authorize(Some("bob"), AclAction::Subscribe, "#"));
        // The others go by the list and the rules.
        assert!(a.authenticate(Some("admin"), Some(b"s3cret")));
        assert!(!a.authenticate(None, None));
        assert!(a.may_say(Some("admin"), "bob", b"no"));
        assert!(!a.authorize(Some("admin"), AclAction::Subscribe, "bob/#"));
    }
}
