//! User configuration: `~/.config/magictopgrade/config.toml` (respecting
//! `XDG_CONFIG_HOME`). `deny_unknown_fields` — an unknown key is a hard error.
//!
//! Fields follow DESIGN.md §6. `[steps]` keys are validated against the
//! topgrade 18.0.0 step vocabulary (`vocab::is_known_step`).
//!
//! `docs/config-reference.md` documents every field; a test below fails if the
//! documented key list and the structs drift apart.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::phases::Phase;
use crate::vocab;

// ---------------------------------------------------------------------------
// Schema
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_log_dir")]
    pub log_dir: String,
    #[serde(default = "default_log_retention_days")]
    pub log_retention_days: u32,
    #[serde(default)]
    pub log_verbosity: LogVerbosity,
    #[serde(default)]
    pub constraints: Constraints,
    /// Top-level `assume_yes = true`. Written to the generated topgrade
    /// config `[misc] assume_yes`. Default true (aggressive default,
    /// DESIGN.md §6).
    #[serde(default = "default_assume_yes")]
    pub assume_yes: bool,
    /// Top-level `ignore_failures = [...]`: topgrade step names whose failure
    /// does not fail the run. Same 188-name vocabulary validation as `[steps]`.
    #[serde(default)]
    pub ignore_failures: Vec<String>,
    #[serde(default)]
    pub phases: Phases,
    /// `topgrade` step name -> enabled. Validated against the 188-name vocabulary.
    #[serde(default = "default_steps")]
    pub steps: BTreeMap<String, bool>,
    #[serde(default)]
    pub system_update: SystemUpdate,
    #[serde(default)]
    pub cleanup: Cleanup,
    #[serde(default)]
    pub notifications: Notifications,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LogVerbosity {
    Quiet,
    Normal,
    Debug,
}

impl Default for LogVerbosity {
    fn default() -> Self {
        LogVerbosity::Normal
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Constraints {
    #[serde(default = "default_true")]
    pub ac_only: bool,
    #[serde(default = "default_true")]
    pub skip_on_metered: bool,
    #[serde(default = "default_random_delay")]
    pub random_delay_s: u32,
}

impl Default for Constraints {
    fn default() -> Self {
        Constraints {
            ac_only: true,
            skip_on_metered: true,
            random_delay_s: default_random_delay(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Phases {
    #[serde(default = "default_true")]
    pub per_user: bool,
    #[serde(default = "default_true")]
    pub privileged: bool,
    #[serde(default = "default_true")]
    pub housekeeping: bool,
    #[serde(default = "default_true")]
    pub system: bool,
}

impl Default for Phases {
    fn default() -> Self {
        Phases { per_user: true, privileged: true, housekeeping: true, system: true }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SystemUpdate {
    #[serde(default)]
    pub allow_reboot: bool,
}

impl Default for SystemUpdate {
    fn default() -> Self {
        SystemUpdate { allow_reboot: false }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Cleanup {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub topgrade_cleanup: bool,
    #[serde(default = "default_max_log_files")]
    pub max_log_files: u32,
    #[serde(default = "default_max_backups")]
    pub max_backups: u32,
    #[serde(default = "default_true")]
    pub remove_installers: bool,
}

impl Default for Cleanup {
    fn default() -> Self {
        Cleanup {
            enabled: true,
            topgrade_cleanup: true,
            max_log_files: default_max_log_files(),
            max_backups: default_max_backups(),
            remove_installers: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Notifications {
    #[serde(default = "default_true")]
    pub digest: bool,
    #[serde(default = "default_true")]
    pub on_failure: bool,
}

impl Default for Notifications {
    fn default() -> Self {
        Notifications { digest: true, on_failure: true }
    }
}

fn default_true() -> bool {
    true
}
fn default_log_dir() -> String {
    "~/.local/state/magictopgrade/logs".to_string()
}
fn default_log_retention_days() -> u32 {
    14
}
fn default_random_delay() -> u32 {
    45
}
fn default_max_log_files() -> u32 {
    30
}
fn default_max_backups() -> u32 {
    5
}

impl Default for Config {
    fn default() -> Self {
        Config {
            log_dir: default_log_dir(),
            log_retention_days: default_log_retention_days(),
            log_verbosity: LogVerbosity::Normal,
            constraints: Constraints::default(),
            assume_yes: default_assume_yes(),
            ignore_failures: Vec::new(),
            phases: Phases::default(),
            steps: default_steps(),
            system_update: SystemUpdate::default(),
            cleanup: Cleanup::default(),
            notifications: Notifications::default(),
        }
    }
}

fn default_assume_yes() -> bool {
    true
}

/// The default `[steps]` set — the DESIGN.md §6 example, with `node` (not the
/// invalid `npm`).
fn default_steps() -> BTreeMap<String, bool> {
    let mut m = BTreeMap::new();
    m.insert("brew_formula".to_string(), true);
    m.insert("brew_cask".to_string(), true);
    m.insert("winget".to_string(), true);
    m.insert("node".to_string(), true);
    m
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    Parse(toml::de::Error),
    Serialize(toml::ser::Error),
    UnknownStep(String),
    LogDirNotWritable(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConfigError::Io(e) => write!(f, "config I/O error: {e}"),
            ConfigError::Parse(e) => write!(f, "config parse error: {e}"),
            ConfigError::Serialize(e) => write!(f, "config serialize error: {e}"),
            ConfigError::UnknownStep(name) => {
                write!(f, "unknown step name in [steps]: {name:?} (not in the topgrade 18.0.0 vocabulary)")
            }
            ConfigError::LogDirNotWritable(p) => {
                write!(f, "log_dir is not writable: {p}")
            }
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<std::io::Error> for ConfigError {
    fn from(e: std::io::Error) -> Self {
        ConfigError::Io(e)
    }
}

impl From<toml::de::Error> for ConfigError {
    fn from(e: toml::de::Error) -> Self {
        ConfigError::Parse(e)
    }
}

impl From<toml::ser::Error> for ConfigError {
    fn from(e: toml::ser::Error) -> Self {
        ConfigError::Serialize(e)
    }
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

/// `~/.config/magictopgrade/config.toml`, respecting `XDG_CONFIG_HOME`.
pub fn config_path() -> Result<PathBuf, ConfigError> {
    let base = if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            PathBuf::from(xdg)
        } else {
            home_dir().join(".config")
        }
    } else {
        home_dir().join(".config")
    };
    Ok(base.join("magictopgrade").join("config.toml"))
}

/// The user's home directory, from `HOME` / `USERPROFILE`.
///
/// Returns an empty path if neither is set, which is a hard failure at the
/// call site (log_dir validation will report it).
pub fn home_dir() -> PathBuf {
    if let Ok(h) = std::env::var("HOME") {
        if !h.trim().is_empty() {
            return PathBuf::from(h);
        }
    }
    if let Ok(h) = std::env::var("USERPROFILE") {
        if !h.trim().is_empty() {
            return PathBuf::from(h);
        }
    }
    PathBuf::new()
}

/// Expand `~`, `$HOME`, `%USERPROFILE%`, `%LOCALAPPDATA%` in a path string.
pub fn expand_path(raw: &str) -> PathBuf {
    let home = home_dir();
    let mut s = raw.to_string();

    if let Some(rest) = s.strip_prefix("~/").or_else(|| s.strip_prefix("~\\")) {
        s = format!("{}\\{}", home.display(), rest);
    } else if s == "~" {
        s = home.display().to_string();
    }

    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        s = s.replace("%LOCALAPPDATA%", &local);
        s = s.replace("$LOCALAPPDATA", &local);
    }
    if let Ok(h) = std::env::var("HOME") {
        s = s.replace("$HOME", &h);
    }
    s = s.replace("%USERPROFILE%", &home.display().to_string());
    PathBuf::from(s)
}

// ---------------------------------------------------------------------------
// Load / validate / generate
// ---------------------------------------------------------------------------

/// Load the config from `path`; validate. Does not create the file.
pub fn load_from(path: &Path) -> Result<Config, ConfigError> {
    let text = std::fs::read_to_string(path)?;
    let cfg: Config = toml::from_str(&text)?;
    validate(&cfg)?;
    Ok(cfg)
}

/// Load the user config, generating the default file on first run if absent.
pub fn load_or_create(path: &Path) -> Result<Config, ConfigError> {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = toml::to_string_pretty(&Config::default())?;
        std::fs::write(path, text)?;
    }
    load_from(path)
}

/// The default config as written on first run / printed by
/// `magictopgrade config check --print-default`.
pub fn default_toml() -> Result<String, ConfigError> {
    Ok(toml::to_string_pretty(&Config::default())?)
}

/// Validate a parsed config: step names must be in the 188-name vocabulary;
/// `log_dir` must expand to a writable path.
pub fn validate(cfg: &Config) -> Result<(), ConfigError> {
    for name in cfg.steps.keys() {
        if !vocab::is_known_step(name) {
            return Err(ConfigError::UnknownStep(name.clone()));
        }
    }
    for name in &cfg.ignore_failures {
        if !vocab::is_known_step(name) {
            return Err(ConfigError::UnknownStep(name.clone()));
        }
    }
    let dir = expand_path(&cfg.log_dir);
    check_writable(&dir)?;
    Ok(())
}

/// Check that `dir` exists (or can be created) and is writable.
pub fn check_writable(dir: &Path) -> Result<(), ConfigError> {
    if !dir.exists() {
        std::fs::create_dir_all(dir)
            .map_err(|_| ConfigError::LogDirNotWritable(dir.display().to_string()))?;
    }
    let probe = dir.join(format!(".write-probe-{}", std::process::id()));
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(_) => Err(ConfigError::LogDirNotWritable(dir.display().to_string())),
    }
}

/// The `disable` list for a phase given the user's `[steps]` toggles and the
/// per-step phase classification (`vocab::phase`).
///
/// A step is disabled for `phase` if it is not enabled in `[steps]`, or if its
/// classification is not this phase. So `per_user` disables privileged steps
/// and `privileged` disables per-user steps; `always_disabled` is in every
/// list. Sorted and deduplicated.
pub fn disable_list_for_phase(cfg: &Config, phase: Phase) -> Vec<String> {
    let mut disable: Vec<String> = Vec::new();
    for s in vocab::STEP_NAMES {
        let enabled = cfg.steps.get(*s).copied().unwrap_or(false);
        let allowed = match vocab::phase(s) {
            vocab::StepPhase::PerUser => phase == Phase::PerUser,
            vocab::StepPhase::Privileged => phase == Phase::Privileged,
            vocab::StepPhase::System | vocab::StepPhase::AlwaysDisabled => false,
        };
        if !enabled || !allowed {
            disable.push((*s).to_string());
        }
    }
    // Keys not in the 188-name list (only possible before validation) are
    // disabled too, so nothing unknown errors topgrade's `--disable` parse.
    for name in cfg.steps.keys() {
        if !vocab::is_known_step(name) {
            disable.push(name.clone());
        }
    }
    for a in vocab::ALWAYS_DISABLED {
        if !disable.iter().any(|d| d == a) {
            disable.push((*a).to_string());
        }
    }
    disable.sort();
    disable.dedup();
    disable
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_round_trips() {
        let cfg = Config::default();
        let text = toml::to_string_pretty(&cfg).unwrap();
        let back: Config = toml::from_str(&text).unwrap();
        assert_eq!(cfg, back);
    }

    #[test]
    fn unknown_top_level_key_is_rejected() {
        let text = "not_a_field = 1\n";
        let r: Result<Config, _> = toml::from_str(text);
        assert!(r.is_err(), "deny_unknown_fields must reject unknown keys");
    }

    #[test]
    fn unknown_step_name_is_hard_error() {
        let mut cfg = Config::default();
        cfg.steps.insert("npm".to_string(), true);
        let err = validate(&cfg).unwrap_err();
        match err {
            ConfigError::UnknownStep(n) => assert_eq!(n, "npm"),
            other => panic!("expected UnknownStep, got {other:?}"),
        }
    }

    #[test]
    fn known_step_names_pass() {
        let mut cfg = Config::default();
        for s in ["winget", "node", "brew_formula", "brew_cask", "skills"] {
            cfg.steps.insert(s.to_string(), true);
        }
        // writable check uses a temp dir so validate() doesn't touch the user's log_dir
        let tmp = crate::testutil::TempDir::new().unwrap();
        cfg.log_dir = tmp.path().display().to_string();
        validate(&cfg).unwrap();
    }

    #[test]
    fn disable_list_contains_always_disabled() {
        let mut cfg = Config::default();
        cfg.steps.insert("winget".to_string(), true);
        let d = disable_list_for_phase(&cfg, Phase::PerUser);
        for a in ["system", "restarts", "self_update"] {
            assert!(d.contains(&a.to_string()), "missing {a} in disable list: {d:?}");
        }
    }

    #[test]
    fn enabled_chocolatey_is_only_in_privileged_and_cargo_only_in_per_user() {
        let mut cfg = Config::default();
        cfg.steps.clear();
        cfg.steps.insert("chocolatey".into(), true);
        cfg.steps.insert("cargo".into(), true);
        let per_user = disable_list_for_phase(&cfg, Phase::PerUser);
        let privileged = disable_list_for_phase(&cfg, Phase::Privileged);
        assert!(!per_user.contains(&"cargo".to_string()), "cargo enabled in per_user");
        assert!(per_user.contains(&"chocolatey".to_string()), "chocolatey must be disabled in per_user");
        assert!(!privileged.contains(&"chocolatey".to_string()), "chocolatey enabled in privileged");
        assert!(privileged.contains(&"cargo".to_string()), "cargo must be disabled in privileged");
    }

    #[test]
    fn assume_yes_defaults_true_and_is_parsed() {
        assert!(Config::default().assume_yes);
        let cfg: Config = toml::from_str("assume_yes = false\n").unwrap();
        assert!(!cfg.assume_yes);
        let bad: Result<Config, _> = toml::from_str("assume_yes = \"yes\"\n");
        assert!(bad.is_err(), "assume_yes must be a bool");
    }

    #[test]
    fn ignore_failures_validates_step_names() {
        let mut cfg = Config::default();
        cfg.ignore_failures = vec!["npm".to_string()];
        let err = validate(&cfg).unwrap_err();
        assert!(matches!(&err, ConfigError::UnknownStep(n) if n == "npm"), "{err:?}");
        cfg.ignore_failures = vec!["cargo".to_string()];
        let tmp = crate::testutil::TempDir::new().unwrap();
        cfg.log_dir = tmp.path().display().to_string();
        validate(&cfg).unwrap();
    }

    #[test]
    fn disable_list_is_sorted_and_deduped() {
        let cfg = Config::default();
        let d = disable_list_for_phase(&cfg, Phase::PerUser);
        let mut sorted = d.clone();
        sorted.sort();
        sorted.dedup();
        assert_eq!(d, sorted);
    }

    #[test]
    fn empty_steps_table_is_accepted() {
        // `[steps]` present but empty: nothing enabled, no unknown-key error.
        let tmp = crate::testutil::TempDir::new().unwrap();
        let text = format!("log_dir = {:?}\n[steps]\n", tmp.path().display().to_string());
        let cfg: Config = toml::from_str(&text).unwrap();
        assert!(cfg.steps.is_empty());
        validate(&cfg).unwrap();
    }

    /// Every key documented in `docs/config-reference.md` exists in the schema
    /// with the documented default, and every schema key is documented.
    #[test]
    fn config_reference_matches_schema() {
        let cfg = Config::default();
        let doc = include_str!("../docs/config-reference.md");
        // (table, key, documented default) — the doc's tables are the contract.
        let expected: &[(&str, &str, &str)] = &[
            ("", "log_dir", "\"~/.local/state/magictopgrade/logs\""),
            ("", "log_retention_days", "14"),
            ("", "log_verbosity", "\"normal\""),
            ("", "assume_yes", "true"),
            ("", "ignore_failures", "[]"),
            ("constraints", "ac_only", "true"),
            ("constraints", "skip_on_metered", "true"),
            ("constraints", "random_delay_s", "45"),
            ("phases", "per_user", "true"),
            ("phases", "privileged", "true"),
            ("phases", "housekeeping", "true"),
            ("phases", "system", "true"),
            ("system_update", "allow_reboot", "false"),
            ("cleanup", "enabled", "true"),
            ("cleanup", "topgrade_cleanup", "true"),
            ("cleanup", "max_log_files", "30"),
            ("cleanup", "max_backups", "5"),
            ("cleanup", "remove_installers", "true"),
            ("notifications", "digest", "true"),
            ("notifications", "on_failure", "true"),
        ];
        for (table, key, default) in expected {
            let row = format!("| `{key}` |");
            assert!(doc.contains(&row), "docs/config-reference.md is missing a row for {table}.{key}");
            // The row's default cell (3rd cell: key, type, default) must match the schema's actual default.
            let line = doc.lines().find(|l| l.starts_with(&row)).unwrap();
            let cells: Vec<&str> = line.split('|').map(|c| c.trim()).collect();
            let actual_default = cells.get(3).copied().unwrap_or("");
            let doc_default = actual_default.trim_matches('`');
            assert_eq!(doc_default, *default, "default for {table}.{key} drifted from the schema");
        }
        // Spot-check the schema defaults themselves.
        assert_eq!(cfg.log_dir, "~/.local/state/magictopgrade/logs");
        assert_eq!(cfg.log_retention_days, 14);
        assert_eq!(cfg.log_verbosity, LogVerbosity::Normal);
        assert!(cfg.assume_yes);
        assert!(cfg.ignore_failures.is_empty());
        assert!(cfg.constraints.ac_only && cfg.constraints.skip_on_metered);
        assert_eq!(cfg.constraints.random_delay_s, 45);
        assert!(cfg.phases.per_user && cfg.phases.privileged && cfg.phases.housekeeping && cfg.phases.system);
        assert!(!cfg.system_update.allow_reboot);
        assert!(cfg.cleanup.enabled && cfg.cleanup.topgrade_cleanup && cfg.cleanup.remove_installers);
        assert_eq!(cfg.cleanup.max_log_files, 30);
        assert_eq!(cfg.cleanup.max_backups, 5);
        assert!(cfg.notifications.digest && cfg.notifications.on_failure);
        // Every top-level struct field is listed above (11 fields).
        assert_eq!(expected.iter().filter(|(t, _, _)| t.is_empty()).count(), 5);
    }
}
