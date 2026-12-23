// SPDX-License-Identifier: Apache-2.0
//! Layered node configuration: defaults < config file < environment < flags.
//!
//! The cave-home node config is modelled as typed structs (no YAML crate is
//! required — a parsed file is represented as a [`ConfigLayer`] of optional
//! fields). The four layers are merged with **strict, documented precedence**,
//! then validated into a [`Config`]. The merge is pure and deterministic, so
//! the precedence is unit-tested directly.
//!
//! Precedence, lowest to highest:
//!
//! 1. [`ConfigLayer::defaults`] — the built-in defaults.
//! 2. the config-file layer.
//! 3. the environment layer.
//! 4. the command-line-flag layer.
//!
//! A field set in a higher layer overrides the same field in every lower layer.
//! A field left `None` in a layer is transparent — it does not clear a value a
//! lower layer set.

use crate::Component;
use crate::sign_in::FILE_NAME;
use cave_home_portal_server::People;
use cave_home_sign_in::Purpose;
use std::collections::BTreeSet;
use std::fmt;
use std::path::Path;

/// The role a node plays in the cluster (Charter §5 deployment topology).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeRole {
    /// Primary hub: broker, radios, automation engine, Portal.
    Hub,
    /// Active-passive failover companion to the hub.
    Secondary,
    /// ML / GPU off-load node (e.g. camera inference).
    Ml,
}

impl NodeRole {
    /// Parse a role from its lowercase config token.
    #[must_use]
    pub fn from_str_ci(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "hub" => Some(Self::Hub),
            "secondary" => Some(Self::Secondary),
            "ml" => Some(Self::Ml),
            _ => None,
        }
    }

    /// The lowercase canonical token for this role.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Hub => "hub",
            Self::Secondary => "secondary",
            Self::Ml => "ml",
        }
    }

    /// The pillars a fresh node of this role enables by default. The hub runs
    /// the whole household stack; secondary mirrors the automation core for
    /// failover; an ML node only off-loads camera inference.
    #[must_use]
    pub fn default_components(self) -> BTreeSet<Component> {
        match self {
            Self::Hub => Component::ALL.into_iter().collect(),
            Self::Secondary => [Component::Orchestration, Component::Broker, Component::Core]
                .into_iter()
                .collect(),
            Self::Ml => [Component::Orchestration, Component::Cameras]
                .into_iter()
                .collect(),
        }
    }
}

/// How much the parts of the home tell the log about what does not go as it
/// should ([`crate::log`]), the least first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl LogLevel {
    /// Parse a log level from its lowercase token.
    #[must_use]
    pub fn from_str_ci(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "error" => Some(Self::Error),
            "warn" | "warning" => Some(Self::Warn),
            "info" => Some(Self::Info),
            "debug" => Some(Self::Debug),
            "trace" => Some(Self::Trace),
            _ => None,
        }
    }

    /// The lowercase canonical token.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warn => "warn",
            Self::Info => "info",
            Self::Debug => "debug",
            Self::Trace => "trace",
        }
    }
}

/// One layer of configuration: every field is optional so the merge can tell
/// "set here" from "inherit from below".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConfigLayer {
    /// Where this layer came from (for diagnostics / `config show`).
    pub origin: Layer,
    pub node_name: Option<String>,
    pub role: Option<NodeRole>,
    /// Explicit component set. `None` means "inherit"; `Some(set)` replaces.
    pub components: Option<BTreeSet<Component>>,
    pub data_dir: Option<String>,
    /// The address of the home's own port.
    pub bind_addr: Option<String>,
    /// The home's own port.
    pub bind_port: Option<u16>,
    /// The address the household's devices connect to.
    pub device_addr: Option<String>,
    /// The port the household's devices connect to.
    pub device_port: Option<u16>,
    /// The address of the page of the home.
    pub portal_addr: Option<String>,
    /// The port of the page of the home.
    pub portal_port: Option<u16>,
    pub log_level: Option<LogLevel>,
}

/// Which of the four precedence layers a [`ConfigLayer`] represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layer {
    #[default]
    Defaults,
    File,
    Env,
    Flags,
}

impl Layer {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Defaults => "defaults",
            Self::File => "config file",
            Self::Env => "environment",
            Self::Flags => "command line",
        }
    }
}

impl ConfigLayer {
    /// The built-in defaults layer. These hold when no file/env/flag overrides
    /// them. Role defaults to [`NodeRole::Hub`] (single-box is the common case);
    /// components are left `None` so they fall out of the role unless overridden.
    #[must_use]
    pub fn defaults() -> Self {
        Self {
            origin: Layer::Defaults,
            node_name: Some("cave-home".to_string()),
            role: Some(NodeRole::Hub),
            components: None,
            data_dir: Some("/var/lib/cave-home".to_string()),
            // The home's own port is for programs on this computer:
            // `cavehomectl` looks for the home here.
            bind_addr: Some("127.0.0.1".to_string()),
            bind_port: Some(6443),
            // Devices are other machines, so they connect to any address of
            // this computer, and to the port registered for MQTT, where they
            // look for it.
            device_addr: Some("0.0.0.0".to_string()),
            device_port: Some(1883),
            // The page is for the phones of the family, on the port they
            // know from Home Assistant.
            portal_addr: Some("0.0.0.0".to_string()),
            portal_port: Some(8123),
            log_level: Some(LogLevel::Warn),
        }
    }

    /// An empty layer of the given origin (used to build file/env/flag layers).
    #[must_use]
    pub fn empty(origin: Layer) -> Self {
        Self {
            origin,
            ..Self::default()
        }
    }

    /// Overlay `higher` onto `self`: any field set in `higher` wins; an unset
    /// field in `higher` leaves `self` untouched. The result's `origin` is the
    /// higher layer's origin (it represents the merged-so-far top).
    #[must_use]
    fn overlay(mut self, higher: &Self) -> Self {
        if higher.node_name.is_some() {
            self.node_name.clone_from(&higher.node_name);
        }
        if higher.role.is_some() {
            self.role = higher.role;
        }
        if higher.components.is_some() {
            self.components.clone_from(&higher.components);
        }
        if higher.data_dir.is_some() {
            self.data_dir.clone_from(&higher.data_dir);
        }
        if higher.bind_addr.is_some() {
            self.bind_addr.clone_from(&higher.bind_addr);
        }
        if higher.bind_port.is_some() {
            self.bind_port = higher.bind_port;
        }
        if higher.device_addr.is_some() {
            self.device_addr.clone_from(&higher.device_addr);
        }
        if higher.device_port.is_some() {
            self.device_port = higher.device_port;
        }
        if higher.portal_addr.is_some() {
            self.portal_addr.clone_from(&higher.portal_addr);
        }
        if higher.portal_port.is_some() {
            self.portal_port = higher.portal_port;
        }
        if higher.log_level.is_some() {
            self.log_level = higher.log_level;
        }
        self.origin = higher.origin;
        self
    }
}

/// A fully-merged, validated node configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    pub node_name: String,
    pub role: NodeRole,
    pub components: BTreeSet<Component>,
    pub data_dir: String,
    /// The address of the home's own port.
    pub bind_addr: String,
    /// The home's own port.
    pub bind_port: u16,
    /// The address the household's devices connect to. It is one of its own:
    /// `bind_addr` does not move it.
    pub device_addr: String,
    /// The port the household's devices connect to, on `device_addr`. It is
    /// only opened by a node with [`Component::Broker`].
    pub device_port: u16,
    /// The address of the page of the home, the Portal.
    pub portal_addr: String,
    /// The port of the page of the home, on `portal_addr`. It is only opened
    /// by a node with [`Component::Portal`].
    pub portal_port: u16,
    pub log_level: LogLevel,
}

/// One of the ports of a home.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Port {
    /// The home's own port.
    Own,
    /// The one the devices connect to.
    Devices,
    /// That of the page of the home.
    Page,
}

impl Port {
    /// Whose it is, in the words of the home.
    const fn whose(self) -> &'static str {
        match self {
            Self::Own => "your home itself",
            Self::Devices => "your devices",
            Self::Page => "the page of your home",
        }
    }

    /// The option that sets it.
    const fn option(self) -> &'static str {
        match self {
            Self::Own => "--port",
            Self::Devices => "--device-port",
            Self::Page => "--portal-port",
        }
    }
}

/// Why a configuration is invalid. No panics — every bad input is one of these.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigError {
    /// A required field had no value in any layer (should not happen given the
    /// defaults layer, but modelled so merges that drop defaults are caught).
    Missing(&'static str),
    /// The node name was empty or had disallowed characters.
    BadNodeName(String),
    /// The data dir was empty or not absolute.
    BadDataDir(String),
    /// The bind address was empty.
    BadBindAddr(String),
    /// Port 0 is not a valid listen port.
    BadPort,
    /// The address for the devices was empty.
    BadDeviceAddr,
    /// Port 0 is not a valid port for the devices either.
    BadDevicePort,
    /// The address of the page was empty.
    BadPortalAddr,
    /// Port 0 is not a valid port for the page either.
    BadPortalPort,
    /// These two are given the same port.
    SamePort(u16, [Port; 2]),
    /// An ML node that does not enable the camera pillar has nothing to do.
    MlNodeWithoutCameras,
    /// No components are enabled — the node would do nothing.
    NoComponents,
    /// A pillar was enabled without the orchestration layer that must host it
    /// (Charter §5: everything runs in-process under the orchestration layer).
    MissingOrchestration,
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing(field) => write!(f, "configuration is missing a value for `{field}`"),
            Self::BadNodeName(n) => write!(
                f,
                "the home's name `{n}` is not allowed — use the letters a to z, numbers and dashes"
            ),
            Self::BadDataDir(d) => {
                write!(
                    f,
                    "the data folder `{d}` must be a full path starting with /"
                )
            }
            Self::BadBindAddr(a) => write!(f, "the network address `{a}` is empty"),
            Self::BadPort => write!(f, "the network port must be between 1 and 65535"),
            Self::BadDeviceAddr => write!(
                f,
                "the network address for your devices is empty — write one after \
                 `--device-bind`, or leave that option out"
            ),
            Self::BadDevicePort => write!(
                f,
                "the network port for your devices must be between 1 and 65535"
            ),
            Self::BadPortalAddr => write!(
                f,
                "the network address for the page of your home is empty — write one after \
                 `--portal-bind`, or leave that option out"
            ),
            Self::BadPortalPort => write!(
                f,
                "the network port for the page of your home must be between 1 and 65535"
            ),
            Self::SamePort(port, [one, other]) => write!(
                f,
                "network port {port} is set both for {} and for {} — choose another one for \
                 either of them with `{}` or `{}`",
                one.whose(),
                other.whose(),
                one.option(),
                other.option()
            ),
            Self::MlNodeWithoutCameras => write!(
                f,
                "a camera-helper node must have the Cameras feature turned on, or it has nothing to do"
            ),
            Self::NoComponents => {
                write!(
                    f,
                    "no home features are turned on — this node would do nothing"
                )
            }
            Self::MissingOrchestration => write!(
                f,
                "the home foundation must be turned on for the other features to run"
            ),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    /// Merge the four layers (lowest precedence first) and validate the result.
    ///
    /// `layers` are applied left-to-right with later layers winning. The
    /// canonical call passes `[defaults, file, env, flags]`.
    ///
    /// # Errors
    /// Returns a [`ConfigError`] if the merged config fails validation.
    pub fn from_layers(layers: &[ConfigLayer]) -> Result<Self, ConfigError> {
        let mut acc = ConfigLayer::default();
        for layer in layers {
            acc = acc.overlay(layer);
        }
        Self::resolve(acc)
    }

    /// The conventional pipeline: built-in defaults, then file, then env, then
    /// flags.
    ///
    /// # Errors
    /// Returns a [`ConfigError`] if the merged config fails validation.
    pub fn resolve_standard(
        file: &ConfigLayer,
        env: &ConfigLayer,
        flags: &ConfigLayer,
    ) -> Result<Self, ConfigError> {
        Self::from_layers(&[
            ConfigLayer::defaults(),
            file.clone(),
            env.clone(),
            flags.clone(),
        ])
    }

    fn resolve(merged: ConfigLayer) -> Result<Self, ConfigError> {
        let node_name = merged.node_name.ok_or(ConfigError::Missing("node_name"))?;
        let role = merged.role.ok_or(ConfigError::Missing("role"))?;
        let data_dir = merged.data_dir.ok_or(ConfigError::Missing("data_dir"))?;
        let bind_addr = merged.bind_addr.ok_or(ConfigError::Missing("bind_addr"))?;
        let bind_port = merged.bind_port.ok_or(ConfigError::Missing("bind_port"))?;
        let device_addr = merged
            .device_addr
            .ok_or(ConfigError::Missing("device_addr"))?;
        let device_port = merged
            .device_port
            .ok_or(ConfigError::Missing("device_port"))?;
        let portal_addr = merged
            .portal_addr
            .ok_or(ConfigError::Missing("portal_addr"))?;
        let portal_port = merged
            .portal_port
            .ok_or(ConfigError::Missing("portal_port"))?;
        let log_level = merged.log_level.ok_or(ConfigError::Missing("log_level"))?;

        // Components fall out of the role unless explicitly overridden.
        let components = merged
            .components
            .unwrap_or_else(|| role.default_components());

        let cfg = Self {
            node_name,
            role,
            components,
            data_dir,
            bind_addr,
            bind_port,
            device_addr,
            device_port,
            portal_addr,
            portal_port,
            log_level,
        };
        cfg.validate()?;
        Ok(cfg)
    }

    /// The settings as `config show` prints them, one to a line. Where the two
    /// sign-ins are belongs to it, what they are does not.
    #[must_use]
    pub fn summary(&self) -> String {
        let mut lines = vec![
            format!("Home name:   {}", self.node_name),
            format!("Node kind:   {}", self.role.as_str()),
            format!("Data folder: {}", self.data_dir),
            format!("Network:     {}:{}", self.bind_addr, self.bind_port),
        ];
        let file = |name| Path::new(&self.data_dir).join(name);
        if self.components.contains(&Component::Broker) {
            let (address, port) = (&self.device_addr, self.device_port);
            lines.push(format!("Devices:     {address}:{port}"));
            lines.push(format!("Sign-in:     {}", file(FILE_NAME).display()));
        }
        if self.components.contains(&Component::Portal) {
            let (address, port) = (&self.portal_addr, self.portal_port);
            lines.push(format!("Home page:   {address}:{port}"));
            lines.push(format!(
                "Sign-in:     {}",
                file(People::FILE_NAME).display()
            ));
        }
        lines.push(format!("Detail:      {}", self.log_level.as_str()));
        let features: Vec<&str> = self.components.iter().map(|c| c.friendly_name()).collect();
        lines.push(format!("Features:    {}", features.join(" ")));
        lines.join("\n")
    }

    /// Validate a resolved config. Pure; never panics.
    ///
    /// # Errors
    /// Returns the first [`ConfigError`] found.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let name = self.node_name.trim();
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(ConfigError::BadNodeName(self.node_name.clone()));
        }
        if self.data_dir.trim().is_empty() || !self.data_dir.starts_with('/') {
            return Err(ConfigError::BadDataDir(self.data_dir.clone()));
        }
        if self.bind_addr.trim().is_empty() {
            return Err(ConfigError::BadBindAddr(self.bind_addr.clone()));
        }
        if self.bind_port == 0 {
            return Err(ConfigError::BadPort);
        }
        if self.device_addr.trim().is_empty() {
            return Err(ConfigError::BadDeviceAddr);
        }
        if self.device_port == 0 {
            return Err(ConfigError::BadDevicePort);
        }
        if self.portal_addr.trim().is_empty() {
            return Err(ConfigError::BadPortalAddr);
        }
        if self.portal_port == 0 {
            return Err(ConfigError::BadPortalPort);
        }
        for (one, other, both) in [
            (self.bind_port, self.device_port, [Port::Own, Port::Devices]),
            (self.bind_port, self.portal_port, [Port::Own, Port::Page]),
            (
                self.device_port,
                self.portal_port,
                [Port::Devices, Port::Page],
            ),
        ] {
            if one == other {
                return Err(ConfigError::SamePort(one, both));
            }
        }
        if self.components.is_empty() {
            return Err(ConfigError::NoComponents);
        }
        // Charter §5: pillars run in-process under the orchestration layer, so
        // it must be present whenever any other pillar is enabled.
        let only_orchestration =
            self.components.len() == 1 && self.components.contains(&Component::Orchestration);
        if !self.components.contains(&Component::Orchestration) && !only_orchestration {
            return Err(ConfigError::MissingOrchestration);
        }
        if self.role == NodeRole::Ml && !self.components.contains(&Component::Cameras) {
            return Err(ConfigError::MlNodeWithoutCameras);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn flags_layer() -> ConfigLayer {
        ConfigLayer::empty(Layer::Flags)
    }

    #[test]
    fn a_name_that_is_not_allowed_comes_with_the_letters_that_are() {
        let mut flags = flags_layer();
        flags.node_name = Some("Zuhause-Müller".to_owned());
        let refused = Config::from_layers(&[ConfigLayer::defaults(), flags]);
        let said = refused.map_or_else(|error| error.to_string(), |_| String::new());
        assert!(said.contains("the letters a to z"), "{said}");
    }

    #[test]
    fn defaults_alone_resolve_to_a_valid_hub() -> TestResult {
        let cfg = Config::from_layers(&[ConfigLayer::defaults()])?;
        assert_eq!(cfg.node_name, "cave-home");
        assert_eq!(cfg.role, NodeRole::Hub);
        assert_eq!(cfg.bind_port, 6443);
        assert_eq!(cfg.log_level, LogLevel::Warn);
        // Hub enables every pillar.
        assert_eq!(cfg.components, Component::ALL.into_iter().collect());
        Ok(())
    }

    #[test]
    fn the_home_itself_is_only_open_to_programs_on_this_computer_by_default() -> TestResult {
        let cfg = Config::from_layers(&[ConfigLayer::defaults()])?;
        // `cavehomectl get` looks for the home at this address and this port
        // (`DEFAULT_SERVER` in crates/cave-home-cli/src/commands/get.rs).
        let home: std::net::SocketAddr = format!("{}:{}", cfg.bind_addr, cfg.bind_port).parse()?;
        assert_eq!(home, "127.0.0.1:6443".parse()?);
        assert!(home.ip().is_loopback());
        Ok(())
    }

    #[test]
    fn file_overrides_defaults() -> TestResult {
        let mut file = ConfigLayer::empty(Layer::File);
        file.node_name = Some("livingroom".to_string());
        file.bind_port = Some(9000);
        let cfg = Config::resolve_standard(&file, &ConfigLayer::empty(Layer::Env), &flags_layer())?;
        assert_eq!(cfg.node_name, "livingroom");
        assert_eq!(cfg.bind_port, 9000);
        // Untouched fields fall back to defaults.
        assert_eq!(cfg.log_level, LogLevel::Warn);
        Ok(())
    }

    #[test]
    fn env_overrides_file() -> TestResult {
        let mut file = ConfigLayer::empty(Layer::File);
        file.bind_port = Some(9000);
        file.log_level = Some(LogLevel::Error);
        let mut env = ConfigLayer::empty(Layer::Env);
        env.bind_port = Some(9100);
        let cfg = Config::resolve_standard(&file, &env, &flags_layer())?;
        assert_eq!(cfg.bind_port, 9100, "env beats file");
        assert_eq!(
            cfg.log_level,
            LogLevel::Error,
            "file value kept where env silent"
        );
        Ok(())
    }

    #[test]
    fn flags_override_everything() -> TestResult {
        let mut file = ConfigLayer::empty(Layer::File);
        file.bind_port = Some(9000);
        let mut env = ConfigLayer::empty(Layer::Env);
        env.bind_port = Some(9100);
        let mut flags = flags_layer();
        flags.bind_port = Some(9200);
        let cfg = Config::resolve_standard(&file, &env, &flags)?;
        assert_eq!(cfg.bind_port, 9200, "flags are the highest layer");
        Ok(())
    }

    #[test]
    fn full_four_layer_precedence_chain() -> TestResult {
        // Each layer sets a distinct field plus a contested one; assert the
        // contested field tracks the highest layer that set it.
        let mut file = ConfigLayer::empty(Layer::File);
        file.node_name = Some("from-file".to_string());
        file.data_dir = Some("/data/file".to_string());
        file.bind_port = Some(1);

        let mut env = ConfigLayer::empty(Layer::Env);
        env.bind_addr = Some("10.0.0.1".to_string());
        env.bind_port = Some(2);

        let mut flags = flags_layer();
        flags.log_level = Some(LogLevel::Debug);
        flags.bind_port = Some(3);

        let cfg = Config::resolve_standard(&file, &env, &flags)?;
        assert_eq!(cfg.node_name, "from-file"); // only file set it
        assert_eq!(cfg.data_dir, "/data/file"); // only file set it
        assert_eq!(cfg.bind_addr, "10.0.0.1"); // only env set it
        assert_eq!(cfg.log_level, LogLevel::Debug); // only flags set it
        assert_eq!(cfg.bind_port, 3); // contested -> flags wins
        Ok(())
    }

    #[test]
    fn unset_higher_layer_field_does_not_clear_lower() -> TestResult {
        let mut file = ConfigLayer::empty(Layer::File);
        file.node_name = Some("keepme".to_string());
        // env + flags silent on node_name.
        let cfg = Config::resolve_standard(&file, &ConfigLayer::empty(Layer::Env), &flags_layer())?;
        assert_eq!(cfg.node_name, "keepme");
        Ok(())
    }

    #[test]
    fn role_can_be_overridden_by_a_layer() -> TestResult {
        let mut flags = flags_layer();
        flags.role = Some(NodeRole::Secondary);
        let cfg = Config::resolve_standard(
            &ConfigLayer::empty(Layer::File),
            &ConfigLayer::empty(Layer::Env),
            &flags,
        )?;
        assert_eq!(cfg.role, NodeRole::Secondary);
        // Secondary's default component set is a strict subset.
        assert!(cfg.components.contains(&Component::Core));
        assert!(!cfg.components.contains(&Component::Cameras));
        Ok(())
    }

    #[test]
    fn explicit_components_override_role_defaults() -> TestResult {
        let mut flags = flags_layer();
        flags.role = Some(NodeRole::Hub);
        flags.components = Some(
            [Component::Orchestration, Component::Core]
                .into_iter()
                .collect(),
        );
        let cfg = Config::resolve_standard(
            &ConfigLayer::empty(Layer::File),
            &ConfigLayer::empty(Layer::Env),
            &flags,
        )?;
        assert_eq!(
            cfg.components,
            [Component::Orchestration, Component::Core]
                .into_iter()
                .collect()
        );
        Ok(())
    }

    #[test]
    fn ml_role_defaults_include_cameras() -> TestResult {
        let mut flags = flags_layer();
        flags.role = Some(NodeRole::Ml);
        let cfg = Config::resolve_standard(
            &ConfigLayer::empty(Layer::File),
            &ConfigLayer::empty(Layer::Env),
            &flags,
        )?;
        assert!(cfg.components.contains(&Component::Cameras));
        Ok(())
    }

    #[test]
    fn bad_node_name_rejected() -> TestResult {
        let mut flags = flags_layer();
        flags.node_name = Some("living room!".to_string());
        let err = Config::resolve_standard(
            &ConfigLayer::empty(Layer::File),
            &ConfigLayer::empty(Layer::Env),
            &flags,
        )
        .err()
        .ok_or("the invalid configuration was accepted")?;
        assert!(matches!(err, ConfigError::BadNodeName(_)));
        Ok(())
    }

    #[test]
    fn empty_node_name_rejected() -> TestResult {
        let mut flags = flags_layer();
        flags.node_name = Some("   ".to_string());
        let err = Config::resolve_standard(
            &ConfigLayer::empty(Layer::File),
            &ConfigLayer::empty(Layer::Env),
            &flags,
        )
        .err()
        .ok_or("the invalid configuration was accepted")?;
        assert!(matches!(err, ConfigError::BadNodeName(_)));
        Ok(())
    }

    #[test]
    fn relative_data_dir_rejected() -> TestResult {
        let mut flags = flags_layer();
        flags.data_dir = Some("relative/path".to_string());
        let err = Config::resolve_standard(
            &ConfigLayer::empty(Layer::File),
            &ConfigLayer::empty(Layer::Env),
            &flags,
        )
        .err()
        .ok_or("the invalid configuration was accepted")?;
        assert!(matches!(err, ConfigError::BadDataDir(_)));
        Ok(())
    }

    #[test]
    fn zero_port_rejected() -> TestResult {
        let mut flags = flags_layer();
        flags.bind_port = Some(0);
        let err = Config::resolve_standard(
            &ConfigLayer::empty(Layer::File),
            &ConfigLayer::empty(Layer::Env),
            &flags,
        )
        .err()
        .ok_or("the invalid configuration was accepted")?;
        assert_eq!(err, ConfigError::BadPort);
        Ok(())
    }

    #[test]
    fn empty_components_rejected() -> TestResult {
        let mut flags = flags_layer();
        flags.components = Some(BTreeSet::new());
        let err = Config::resolve_standard(
            &ConfigLayer::empty(Layer::File),
            &ConfigLayer::empty(Layer::Env),
            &flags,
        )
        .err()
        .ok_or("the invalid configuration was accepted")?;
        assert_eq!(err, ConfigError::NoComponents);
        Ok(())
    }

    #[test]
    fn pillars_without_orchestration_rejected() -> TestResult {
        let mut flags = flags_layer();
        flags.components = Some([Component::Core, Component::Portal].into_iter().collect());
        let err = Config::resolve_standard(
            &ConfigLayer::empty(Layer::File),
            &ConfigLayer::empty(Layer::Env),
            &flags,
        )
        .err()
        .ok_or("the invalid configuration was accepted")?;
        assert_eq!(err, ConfigError::MissingOrchestration);
        Ok(())
    }

    #[test]
    fn ml_role_without_cameras_rejected() -> TestResult {
        let mut flags = flags_layer();
        flags.role = Some(NodeRole::Ml);
        flags.components = Some(BTreeSet::from([Component::Orchestration]));
        let err = Config::resolve_standard(
            &ConfigLayer::empty(Layer::File),
            &ConfigLayer::empty(Layer::Env),
            &flags,
        )
        .err()
        .ok_or("the invalid configuration was accepted")?;
        assert_eq!(err, ConfigError::MlNodeWithoutCameras);
        Ok(())
    }

    #[test]
    fn role_and_loglevel_parsing_is_case_insensitive() {
        assert_eq!(NodeRole::from_str_ci("HUB"), Some(NodeRole::Hub));
        assert_eq!(NodeRole::from_str_ci(" Ml "), Some(NodeRole::Ml));
        assert_eq!(NodeRole::from_str_ci("worker"), None);
        assert_eq!(LogLevel::from_str_ci("WARNING"), Some(LogLevel::Warn));
        assert_eq!(LogLevel::from_str_ci("trace"), Some(LogLevel::Trace));
        assert_eq!(LogLevel::from_str_ci("loud"), None);
    }

    #[test]
    fn error_messages_are_grandma_friendly() {
        // No implementation jargon in the user-facing error text (Charter §6.3).
        let msg = ConfigError::MissingOrchestration.to_string();
        let lower = msg.to_ascii_lowercase();
        for jargon in ["orchestration", "k3s", "pod", "kubelet"] {
            assert!(!lower.contains(jargon), "jargon `{jargon}` leaked: {msg}");
        }
    }

    // ---- the address and the port for the household's devices --------------

    /// The configuration of these flags and the defaults.
    fn with_flags(flags: &ConfigLayer) -> Result<Config, ConfigError> {
        Config::resolve_standard(
            &ConfigLayer::empty(Layer::File),
            &ConfigLayer::empty(Layer::Env),
            flags,
        )
    }

    #[test]
    fn devices_connect_to_port_1883_by_default() -> TestResult {
        let cfg = with_flags(&flags_layer())?;
        assert_eq!(cfg.device_port, 1883);
        // The home itself has another one.
        assert_eq!(cfg.bind_port, 6443);
        Ok(())
    }

    #[test]
    fn the_device_port_follows_the_order_of_the_layers() -> TestResult {
        let layer = |origin, port| ConfigLayer {
            device_port: port,
            ..ConfigLayer::empty(origin)
        };
        // File, environment, flags, and the port that counts.
        let cases = [
            (Some(2001), None, None, 2001),
            (Some(2001), Some(2002), None, 2002),
            (Some(2001), Some(2002), Some(2003), 2003),
            (None, None, Some(2003), 2003),
            (Some(2001), None, Some(2003), 2003),
        ];
        for (file, env, flags, expected) in cases {
            let cfg = Config::resolve_standard(
                &layer(Layer::File, file),
                &layer(Layer::Env, env),
                &layer(Layer::Flags, flags),
            )?;
            assert_eq!(cfg.device_port, expected);
            assert_eq!(cfg.bind_port, 6443);
        }
        Ok(())
    }

    #[test]
    fn device_port_zero_rejected() {
        let mut flags = flags_layer();
        flags.device_port = Some(0);
        assert_eq!(with_flags(&flags).err(), Some(ConfigError::BadDevicePort));
    }

    #[test]
    fn one_port_for_the_home_and_for_the_devices_rejected() {
        let mut both = flags_layer();
        both.bind_port = Some(4000);
        both.device_port = Some(4000);
        let same = |port| Some(ConfigError::SamePort(port, [Port::Own, Port::Devices]));
        assert_eq!(with_flags(&both).err(), same(4000));
        // One of them set to what the other one is by default.
        let mut home = flags_layer();
        home.bind_port = Some(1883);
        assert_eq!(with_flags(&home).err(), same(1883));
        let mut devices = flags_layer();
        devices.device_port = Some(6443);
        assert_eq!(with_flags(&devices).err(), same(6443));
    }

    #[test]
    fn a_config_without_a_device_port_is_missing_a_value() {
        let mut defaults = ConfigLayer::defaults();
        defaults.device_port = None;
        assert_eq!(
            Config::from_layers(&[defaults]).err(),
            Some(ConfigError::Missing("device_port"))
        );
    }

    #[test]
    fn devices_connect_to_every_address_of_the_computer_by_default() -> TestResult {
        assert_eq!(with_flags(&flags_layer())?.device_addr, "0.0.0.0");
        Ok(())
    }

    #[test]
    fn the_address_of_the_home_and_the_one_for_the_devices_do_not_move_each_other() -> TestResult {
        let defaults = with_flags(&flags_layer())?;

        let mut home = flags_layer();
        home.bind_addr = Some("127.0.0.2".to_string());
        let cfg = with_flags(&home)?;
        assert_eq!(cfg.bind_addr, "127.0.0.2");
        assert_eq!(cfg.device_addr, defaults.device_addr);

        let mut devices = flags_layer();
        devices.device_addr = Some("127.0.0.3".to_string());
        let cfg = with_flags(&devices)?;
        assert_eq!(cfg.bind_addr, defaults.bind_addr);
        assert_eq!(cfg.device_addr, "127.0.0.3");
        Ok(())
    }

    #[test]
    fn the_address_for_the_devices_follows_the_order_of_the_layers() -> TestResult {
        let layer = |origin, address: Option<&str>| ConfigLayer {
            device_addr: address.map(str::to_string),
            ..ConfigLayer::empty(origin)
        };
        // File, environment, flags, and the address that counts.
        let cases = [
            (Some("127.0.0.4"), None, None, "127.0.0.4"),
            (Some("127.0.0.4"), Some("127.0.0.5"), None, "127.0.0.5"),
            (
                Some("127.0.0.4"),
                Some("127.0.0.5"),
                Some("127.0.0.6"),
                "127.0.0.6",
            ),
            (None, None, Some("127.0.0.6"), "127.0.0.6"),
            (Some("127.0.0.4"), None, Some("127.0.0.6"), "127.0.0.6"),
        ];
        for (file, env, flags, expected) in cases {
            let cfg = Config::resolve_standard(
                &layer(Layer::File, file),
                &layer(Layer::Env, env),
                &layer(Layer::Flags, flags),
            )?;
            assert_eq!(cfg.device_addr, expected);
        }
        Ok(())
    }

    #[test]
    fn an_empty_address_is_rejected_and_the_message_says_which_one_it_is() {
        for empty in ["", "   "] {
            let mut devices = flags_layer();
            devices.device_addr = Some(empty.to_string());
            assert_eq!(with_flags(&devices).err(), Some(ConfigError::BadDeviceAddr));
            let mut home = flags_layer();
            home.bind_addr = Some(empty.to_string());
            assert_eq!(
                with_flags(&home).err(),
                Some(ConfigError::BadBindAddr(empty.to_string()))
            );
        }
        let message = ConfigError::BadDeviceAddr.to_string();
        assert!(message.contains("your devices"), "{message}");
        assert!(message.contains("`--device-bind`"), "{message}");
    }

    #[test]
    fn a_config_without_an_address_for_the_devices_is_missing_a_value() {
        let mut defaults = ConfigLayer::defaults();
        defaults.device_addr = None;
        assert_eq!(
            Config::from_layers(&[defaults]).err(),
            Some(ConfigError::Missing("device_addr"))
        );
    }

    #[test]
    fn the_summary_says_where_devices_connect_and_where_their_sign_in_is() -> TestResult {
        let mut flags = flags_layer();
        flags.bind_addr = Some("192.168.1.2".to_string());
        flags.device_addr = Some("192.0.2.7".to_string());
        flags.device_port = Some(2883);
        flags.data_dir = Some("/data".to_string());
        let summary = with_flags(&flags)?.summary();
        assert!(summary.contains("192.168.1.2:6443"), "{summary}");
        assert!(summary.contains("192.0.2.7:2883"), "{summary}");
        let file = format!("/data/{}", crate::sign_in::FILE_NAME);
        assert!(summary.contains(&file), "{summary}");

        // Nothing about devices for a node they do not connect to.
        flags.role = Some(NodeRole::Ml);
        let summary = with_flags(&flags)?.summary();
        assert!(!summary.contains("192.0.2.7"), "{summary}");
        assert!(!summary.contains("2883"), "{summary}");
        assert!(!summary.contains(&file), "{summary}");
        Ok(())
    }

    #[test]
    fn what_a_person_reads_about_the_devices_is_free_of_technical_words() -> TestResult {
        let texts = [
            ConfigError::BadDeviceAddr.to_string(),
            ConfigError::BadDevicePort.to_string(),
            ConfigError::SamePort(1883, [Port::Own, Port::Devices]).to_string(),
            with_flags(&flags_layer())?.summary(),
        ];
        for text in texts {
            let lower = text.to_ascii_lowercase();
            for word in ["mqtt", "broker", "topic", "client", "credential", "token"] {
                assert!(!lower.contains(word), "`{word}` in: {text}");
            }
        }
        Ok(())
    }

    // ---- the address and the port of the page of the home --------------------

    #[test]
    fn the_page_is_on_port_8123_of_every_address_of_the_computer_by_default() -> TestResult {
        let cfg = with_flags(&flags_layer())?;
        assert_eq!(cfg.portal_addr, "0.0.0.0");
        assert_eq!(cfg.portal_port, 8123);
        Ok(())
    }

    #[test]
    fn the_place_of_the_page_follows_the_order_of_the_layers_and_moves_nothing_else() -> TestResult
    {
        let layer = |origin, place: Option<(&str, u16)>| ConfigLayer {
            portal_addr: place.map(|(address, _)| address.to_string()),
            portal_port: place.map(|(_, port)| port),
            ..ConfigLayer::empty(origin)
        };
        let (one, two, three) = (("127.0.0.4", 1), ("127.0.0.5", 2), ("127.0.0.6", 3));
        // File, environment, flags, and what counts.
        let cases = [
            (Some(one), None, None, one),
            (Some(one), Some(two), None, two),
            (Some(one), Some(two), Some(three), three),
            (None, None, Some(three), three),
            (Some(one), None, Some(three), three),
        ];
        let defaults = with_flags(&flags_layer())?;
        for (file, env, flags, (address, port)) in cases {
            let cfg = Config::resolve_standard(
                &layer(Layer::File, file),
                &layer(Layer::Env, env),
                &layer(Layer::Flags, flags),
            )?;
            let expected = Config {
                portal_addr: address.to_string(),
                portal_port: port,
                ..defaults.clone()
            };
            assert_eq!(cfg, expected);
        }
        Ok(())
    }

    #[test]
    fn a_page_without_an_address_or_a_port_is_rejected() {
        for empty in ["", "   "] {
            let mut flags = flags_layer();
            flags.portal_addr = Some(empty.to_string());
            assert_eq!(with_flags(&flags).err(), Some(ConfigError::BadPortalAddr));
        }
        let mut flags = flags_layer();
        flags.portal_port = Some(0);
        assert_eq!(with_flags(&flags).err(), Some(ConfigError::BadPortalPort));

        let mut defaults = ConfigLayer::defaults();
        defaults.portal_addr = None;
        assert_eq!(
            Config::from_layers(&[defaults]).err(),
            Some(ConfigError::Missing("portal_addr"))
        );
        let mut defaults = ConfigLayer::defaults();
        defaults.portal_port = None;
        assert_eq!(
            Config::from_layers(&[defaults]).err(),
            Some(ConfigError::Missing("portal_port"))
        );
    }

    /// Whichever two of the three ports are the same, the message has the
    /// options with which a person chooses other ones, and not the third.
    #[test]
    fn one_port_for_two_things_is_rejected_and_the_message_names_both() {
        type Set = fn(&mut ConfigLayer);
        let ports: [(&str, Set); 3] = [
            ("`--port`", |flags| flags.bind_port = Some(4000)),
            ("`--device-port`", |flags| flags.device_port = Some(4000)),
            ("`--portal-port`", |flags| flags.portal_port = Some(4000)),
        ];
        for left_out in 0..ports.len() {
            let mut flags = flags_layer();
            for (index, (_, set)) in ports.iter().enumerate() {
                if index != left_out {
                    set(&mut flags);
                }
            }
            let message = with_flags(&flags).err().map(|error| error.to_string());
            let message = message.unwrap_or_default();
            assert!(message.contains("4000"), "{message}");
            for (index, (option, _)) in ports.iter().enumerate() {
                assert_eq!(message.contains(option), index != left_out, "{message}");
            }
        }
        // What one of them is by default is taken as well.
        let mut flags = flags_layer();
        flags.bind_port = Some(8123);
        assert_eq!(
            with_flags(&flags).err(),
            Some(ConfigError::SamePort(8123, [Port::Own, Port::Page]))
        );
    }

    #[test]
    fn the_summary_says_where_the_page_is_and_where_its_sign_in_is() -> TestResult {
        let mut flags = flags_layer();
        flags.portal_addr = Some("192.0.2.8".to_string());
        flags.portal_port = Some(4123);
        flags.data_dir = Some("/data".to_string());
        let summary = with_flags(&flags)?.summary();
        assert!(summary.contains("192.0.2.8:4123"), "{summary}");
        assert!(summary.contains("/data/portal-sign-in.txt"), "{summary}");

        // Only a hub has a page.
        for role in [NodeRole::Secondary, NodeRole::Ml] {
            flags.role = Some(role);
            let summary = with_flags(&flags)?.summary();
            assert!(!summary.contains("192.0.2.8"), "{summary}");
            assert!(!summary.contains("portal"), "{summary}");
        }
        Ok(())
    }

    #[test]
    fn what_a_person_reads_about_the_page_is_free_of_technical_words() {
        let texts = [
            ConfigError::BadPortalAddr.to_string(),
            ConfigError::BadPortalPort.to_string(),
            ConfigError::SamePort(8123, [Port::Devices, Port::Page]).to_string(),
        ];
        for text in texts {
            assert!(text.contains("page"), "{text}");
            for word in ["http", "url", "server", "browser", "web"] {
                assert!(
                    !text.to_ascii_lowercase().contains(word),
                    "`{word}` in: {text}"
                );
            }
        }
    }
}
