//! The four phases, in fixed order (DESIGN.md §3.1).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    PerUser,
    Privileged,
    Housekeeping,
    System,
}

/// Fixed execution order.
pub const PHASE_ORDER: [Phase; 4] =
    [Phase::PerUser, Phase::Privileged, Phase::Housekeeping, Phase::System];

impl Phase {
    /// All four phases in order.
    pub fn all() -> &'static [Phase] {
        &PHASE_ORDER
    }

    /// The lowercase name used in the journal, the CLI and the generated config.
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::PerUser => "per_user",
            Phase::Privileged => "privileged",
            Phase::Housekeeping => "housekeeping",
            Phase::System => "system",
        }
    }

    pub fn parse(s: &str) -> Option<Phase> {
        match s {
            "per_user" => Some(Phase::PerUser),
            "privileged" => Some(Phase::Privileged),
            "housekeeping" => Some(Phase::Housekeeping),
            "system" => Some(Phase::System),
            _ => None,
        }
    }

    /// The phase that must reach terminal state before this one may start.
    pub fn previous(self) -> Option<Phase> {
        match self {
            Phase::PerUser => None,
            Phase::Privileged => Some(Phase::PerUser),
            Phase::Housekeeping => Some(Phase::Privileged),
            Phase::System => Some(Phase::Housekeeping),
        }
    }

    /// Whether this phase invokes topgrade (per_user, privileged) or is driven
    /// directly (housekeeping, system).
    pub fn uses_topgrade(self) -> bool {
        matches!(self, Phase::PerUser | Phase::Privileged)
    }

    /// Whether this phase is enabled in the `[phases]` table.
    pub fn enabled(self, cfg: &crate::config::Phases) -> bool {
        match self {
            Phase::PerUser => cfg.per_user,
            Phase::Privileged => cfg.privileged,
            Phase::Housekeeping => cfg.housekeeping,
            Phase::System => cfg.system,
        }
    }
}

impl std::fmt::Display for Phase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_is_fixed() {
        assert_eq!(Phase::all().len(), 4);
        assert_eq!(Phase::all()[0], Phase::PerUser);
        assert_eq!(Phase::all()[3], Phase::System);
        assert_eq!(Phase::PerUser.previous(), None);
        assert_eq!(Phase::Privileged.previous(), Some(Phase::PerUser));
        assert_eq!(Phase::Housekeeping.previous(), Some(Phase::Privileged));
        assert_eq!(Phase::System.previous(), Some(Phase::Housekeeping));
    }

    #[test]
    fn parse_roundtrips() {
        for p in Phase::all() {
            assert_eq!(Phase::parse(p.as_str()), Some(*p));
        }
        assert_eq!(Phase::parse("nonsense"), None);
    }
}
