//! The helper IPC protocol (shared by the orchestrator client and the
//! `magictopgrade-helper` service).
//!
//! Transport: named pipe `\\.\pipe\magictopgrade-helper` (overridable with
//! `--helper-pipe` for tests). Framing: one JSON object per line, both
//! directions. Fixed verb set: `ping`, `run-phase`, `status`.
//!
//! Argument allowlist: a `run-phase` request may carry only `phase` (must be
//! `privileged`) and `run_id` (safe ASCII identifier). No command, no path, no
//! config path. Anything else is rejected with an `error` line and the helper
//! journals the rejection.

use serde::{Deserialize, Serialize};

/// The default pipe name.
pub const DEFAULT_PIPE: &str = r"\\.\pipe\magictopgrade-helper";

/// The only phase the helper will run.
pub const HELPER_PHASE: &str = "privileged";

/// Phases the helper may run: privileged (topgrade, elevated) and system
/// (Windows Update via COM, elevated).
pub const HELPER_PHASES: [&str; 2] = ["privileged", "system"];

/// Maximum line length accepted on the pipe (one JSON object).
pub const MAX_LINE: usize = 64 * 1024;

/// A request from the orchestrator to the helper.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "verb", rename_all = "kebab-case")]
pub enum Request {
    /// Liveness check, no arguments.
    Ping,
    /// Run the privileged phase topgrade step for `run_id`.
    RunPhase { phase: String, run_id: String },
    /// Helper status, no arguments.
    Status,
}

/// A response from the helper to the orchestrator.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum Response {
    /// Reply to `ping`.
    Pong { version: String },
    /// Reply to `status`.
    Status { running: bool, pid: u32, boot_id: u64 },
    /// Progress line while a phase runs (relayed into the journal).
    Progress { event: String, message: String },
    /// Reply to `run-phase`: the result.
    Result { exit_code: i32, duration_ms: u64, timed_out: bool, message: Option<String> },
    /// Any rejection or failure. `code` is one of: `bad-json`, `unknown-verb`,
    /// `extra-argument`, `bad-argument`, `bad-phase`, `busy`, `internal`,
    /// `bad-client`.
    Error { code: String, message: String },
}

/// Validate a parsed request against the allowlist. Returns the request as
/// `Ok`, or `(code, message)` describing why it is rejected.
pub fn validate(req: &Request) -> Result<(), (String, String)> {
    match req {
        Request::Ping | Request::Status => Ok(()),
        Request::RunPhase { phase, run_id } => {
            if !HELPER_PHASES.contains(&phase.as_str()) {
                return Err((
                    "bad-phase".to_string(),
                    format!("phase must be one of {}; got {phase:?}", HELPER_PHASES.join(", ")),
                ));
            }
            if !valid_run_id(run_id) {
                return Err((
                    "bad-argument".to_string(),
                    format!("run_id must be 1..=64 chars of [A-Za-z0-9._-]; got {run_id:?}"),
                ));
            }
            Ok(())
        }
    }
}

fn valid_run_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.')
}

/// Parse one JSON line into a request, rejecting unknown fields, unknown
/// verbs, malformed JSON, and extra arguments. Returns `Request` or the
/// error `(code, message)` to send back.
pub fn parse_request_line(line: &str) -> Result<Request, (String, String)> {
    let value: serde_json::Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => return Err(("bad-json".to_string(), format!("malformed JSON: {e}"))),
    };
    let Some(obj) = value.as_object() else {
        return Err(("bad-json".to_string(), "request must be a JSON object".to_string()));
    };
    let Some(verb) = obj.get("verb").and_then(|v| v.as_str()) else {
        return Err(("unknown-verb".to_string(), "missing or non-string \"verb\"".to_string()));
    };
    let allowed_keys: &[&str] = match verb {
        "ping" | "status" => &["verb"],
        "run-phase" => &["verb", "phase", "run_id"],
        other => {
            return Err(("unknown-verb".to_string(), format!("unknown verb {other:?}")));
        }
    };
    for key in obj.keys() {
        if !allowed_keys.contains(&key.as_str()) {
            return Err((
                "extra-argument".to_string(),
                format!("unexpected argument {key:?} for verb {verb:?}"),
            ));
        }
    }
    // Allowed keys are present and the right shape.
    let req = match verb {
        "ping" => Request::Ping,
        "status" => Request::Status,
        "run-phase" => {
            let phase = match obj.get("phase").and_then(|v| v.as_str()) {
                Some(p) => p.to_string(),
                None => {
                    return Err(("bad-argument".to_string(), "run-phase requires string \"phase\"".to_string()));
                }
            };
            let run_id = match obj.get("run_id").and_then(|v| v.as_str()) {
                Some(r) => r.to_string(),
                None => {
                    return Err(("bad-argument".to_string(), "run-phase requires string \"run_id\"".to_string()));
                }
            };
            Request::RunPhase { phase, run_id }
        }
        _ => unreachable!(),
    };
    validate(&req)?;
    Ok(req)
}

/// Encode a request as one JSON line (no trailing newline).
pub fn encode_request(req: &Request) -> String {
    serde_json::to_string(req).expect("request serializes")
}

/// Encode a response as one JSON line (no trailing newline).
pub fn encode_response(resp: &Response) -> String {
    serde_json::to_string(resp).expect("response serializes")
}

/// Parse a response line. Returns `None` on malformed input.
pub fn parse_response_line(line: &str) -> Option<Response> {
    serde_json::from_str(line).ok()
}

// ---------------------------------------------------------------------------
// SID validation, pipe ACL from a recorded SID, and client-identity checks
// ---------------------------------------------------------------------------

/// Well-known SID of LocalSystem (SY) and of the built-in Administrators (BA).
pub const SID_SYSTEM: &str = "S-1-5-18";
pub const SID_ADMINISTRATORS: &str = "S-1-5-32-544";

/// Whether `s` is a syntactically valid user-account SID string suitable for
/// recording as the interactive user. Accepts a domain-user SID
/// (`S-1-5-21-<4..=15 numeric sub-authorities>`) made only of digits and single
/// dashes. Rejects role accounts such as `S-1-5-18` (SYSTEM) and
/// `S-1-5-32-544` (Administrators), and anything with whitespace/extra text.
pub fn is_valid_user_sid(s: &str) -> bool {
    let Some(rest) = s.strip_prefix("S-1-5-21-") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('-').collect();
    if !(4..=15).contains(&parts.len()) {
        return false;
    }
    if parts.iter().any(|p| p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit())) {
        return false;
    }
    s != SID_SYSTEM && s != SID_ADMINISTRATORS
}

/// The pipe SDDL when a valid interactive-user SID was recorded:
/// SYSTEM + Administrators + that user, all full access, nobody else.
pub fn pipe_sddl(user_sid: &str) -> String {
    format!("D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{user_sid})")
}

/// The pipe SDDL when no user SID is recorded (or it is invalid): SYSTEM and
/// Administrators only, no user ACE. Never substitutes another SID.
pub fn pipe_sddl_no_user() -> String {
    "D:(A;;GA;;;SY)(A;;GA;;;BA)".to_string()
}

/// Choose the pipe SDDL from the recorded SID: valid -> full form, absent or
/// invalid -> `pipe_sddl_no_user()`.
pub fn pipe_sddl_for_recorded(user_sid: Option<&str>) -> String {
    match user_sid {
        Some(s) if is_valid_user_sid(s) => pipe_sddl(s),
        _ => pipe_sddl_no_user(),
    }
}

/// Whether a connecting client may use the pipe. `recorded_user_sid` is the
/// SID the installer recorded (`None` if absent/invalid); `client_sid` is the
/// SID of the client process's token.
///
/// - Recorded SID present: the client must be that user, SYSTEM, or an
///   Administrator.
/// - No recorded SID: SYSTEM or Administrator clients only.
pub fn client_allowed(recorded_user_sid: Option<&str>, client_sid: &str) -> bool {
    if client_sid.eq_ignore_ascii_case(SID_SYSTEM) || client_sid.eq_ignore_ascii_case(SID_ADMINISTRATORS) {
        return true;
    }
    match recorded_user_sid {
        Some(s) if is_valid_user_sid(s) => client_sid.eq_ignore_ascii_case(s),
        _ => false,
    }
}

/// ACL SDDL for the service-owned `%ProgramData%\MagicTopgrade` directory:
/// SYSTEM + Administrators full control, Users read-only. Inherited by files.
pub fn program_data_acl_sddl() -> String {
    "O:SYG:SYD:(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)(A;OICI;FRFX;;;BU)".to_string()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ping_and_status_parse() {
        assert_eq!(parse_request_line(r#"{"verb":"ping"}"#).unwrap(), Request::Ping);
        assert_eq!(parse_request_line(r#"{"verb":"status"}"#).unwrap(), Request::Status);
    }

    #[test]
    fn run_phase_valid() {
        let r = parse_request_line(r#"{"verb":"run-phase","phase":"privileged","run_id":"run-abc-1"}"#).unwrap();
        assert_eq!(
            r,
            Request::RunPhase { phase: "privileged".into(), run_id: "run-abc-1".into() }
        );
    }

    #[test]
    fn unknown_verb_rejected() {
        let e = parse_request_line(r#"{"verb":"exec","cmd":"rm -rf /"}"#).unwrap_err();
        assert_eq!(e.0, "unknown-verb");
    }

    #[test]
    fn extra_argument_rejected() {
        let e = parse_request_line(r#"{"verb":"run-phase","phase":"privileged","run_id":"r","cmd":"calc"}"#).unwrap_err();
        assert_eq!(e.0, "extra-argument");
        // ping takes no arguments
        let e = parse_request_line(r#"{"verb":"ping","run_id":"r"}"#).unwrap_err();
        assert_eq!(e.0, "extra-argument");
    }

    #[test]
    fn wrong_phase_rejected() {
        for bad in ["per_user", "foo", ""] {
            let e =
                parse_request_line(&format!(r#"{{"verb":"run-phase","phase":"{bad}","run_id":"r"}}"#))
                    .unwrap_err();
            assert_eq!(e.0, "bad-phase");
        }
        // Both helper phases are accepted now.
        for good in ["privileged", "system"] {
            let r = parse_request_line(&format!(
                r#"{{"verb":"run-phase","phase":"{good}","run_id":"r"}}"#
            ))
            .unwrap();
            match r {
                Request::RunPhase { phase, .. } => assert_eq!(phase, good),
                other => panic!("unexpected request {other:?}"),
            }
        }
    }

    #[test]
    fn bad_run_id_rejected() {
        for bad in [r#""""#, r#""../etc""#, r#""a b""#, r#""a/b""#] {
            let line = format!(r#"{{"verb":"run-phase","phase":"privileged","run_id":{bad}}}"#);
            let e = parse_request_line(&line).unwrap_err();
            assert_eq!(e.0, "bad-argument", "{line}");
        }
    }

    #[test]
    fn malformed_json_rejected() {
        let e = parse_request_line("{not json").unwrap_err();
        assert_eq!(e.0, "bad-json");
        let e = parse_request_line(r#"[1,2,3]"#).unwrap_err();
        assert_eq!(e.0, "bad-json");
    }

    #[test]
    fn missing_verb_rejected() {
        let e = parse_request_line(r#"{"phase":"privileged"}"#).unwrap_err();
        assert_eq!(e.0, "unknown-verb");
    }

    #[test]
    fn sddl_is_exact_and_excludes_everyone_else() {
        let s = pipe_sddl("S-1-5-21-111-222-333-1001");
        assert_eq!(s, "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;S-1-5-21-111-222-333-1001)");
        for excluded in ["WD", "BU", "IU", "AU"] {
            assert!(!s.contains(&format!(";;{excluded})")), "{s}");
        }
    }

    #[test]
    fn response_roundtrip() {
        for r in [
            Response::Pong { version: "x".into() },
            Response::Status { running: true, pid: 1, boot_id: 2 },
            Response::Progress { event: "phase_start".into(), message: "m".into() },
            Response::Result { exit_code: 0, duration_ms: 5, timed_out: false, message: None },
            Response::Error { code: "bad-json".into(), message: "m".into() },
            Response::Error { code: "bad-client".into(), message: "m".into() },
        ] {
            let line = encode_response(&r);
            assert!(!line.contains('\n'));
            assert_eq!(parse_response_line(&line), Some(r));
        }
    }

    #[test]
    fn sddl_without_recorded_sid_has_no_user_ace() {
        let s = pipe_sddl_for_recorded(None);
        assert_eq!(s, "D:(A;;GA;;;SY)(A;;GA;;;BA)");
        assert_eq!(s, pipe_sddl_no_user());
        assert!(!s.contains("S-1-5-21"));
        // Invalid recorded values also fall back to the no-user form.
        for bad in ["", "BA", "S-1-5-18", "S-1-5-32-544", "S-1-5-21-1-2-3", "S-1-5-21-a-b-c-1", "not-a-sid"] {
            assert_eq!(pipe_sddl_for_recorded(Some(bad)), pipe_sddl_no_user(), "{bad}");
        }
    }

    #[test]
    fn sddl_with_recorded_sid_uses_it() {
        let s = pipe_sddl_for_recorded(Some("S-1-5-21-111-222-333-1001"));
        assert_eq!(s, "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;S-1-5-21-111-222-333-1001)");
    }

    #[test]
    fn valid_user_sid_shape() {
        assert!(is_valid_user_sid("S-1-5-21-111-222-333-1001"));
        assert!(!is_valid_user_sid("S-1-5-18"));
        assert!(!is_valid_user_sid("S-1-5-32-544"));
        assert!(!is_valid_user_sid("S-1-5-21-1-2-3"));
        assert!(!is_valid_user_sid("S-1-5-21-111-222-333-1001)"));
        assert!(!is_valid_user_sid("s-1-5-21-111-222-333-1001"));
        assert!(!is_valid_user_sid("S-1-5-21-111-222-333-1001\n"));
        assert!(!is_valid_user_sid(""));
    }

    #[test]
    fn client_identity_check() {
        let user = "S-1-5-21-111-222-333-1001";
        let other = "S-1-5-21-999-888-777-1002";
        // Recorded SID: that user, SYSTEM, and Administrators allowed.
        assert!(client_allowed(Some(user), user));
        assert!(client_allowed(Some("S-1-5-21-111-222-333-1001"), "S-1-5-21-111-222-333-1001"));
        assert!(client_allowed(Some(user), SID_SYSTEM));
        assert!(client_allowed(Some(user), SID_ADMINISTRATORS));
        assert!(!client_allowed(Some(user), other));
        assert!(!client_allowed(Some(user), "S-1-5-19"));
        // No recorded SID: SYSTEM/Administrators only, any other user refused.
        assert!(client_allowed(None, SID_SYSTEM));
        assert!(client_allowed(None, SID_ADMINISTRATORS));
        assert!(!client_allowed(None, user));
        assert!(!client_allowed(None, other));
        // Invalid recorded SID behaves like absent.
        assert!(!client_allowed(Some("BA"), user));
        assert!(!client_allowed(Some("garbage"), user));
    }

    #[test]
    fn program_data_acl_shape() {
        let s = program_data_acl_sddl();
        assert!(s.starts_with("O:SYG:SYD:"), "{s}");
        assert!(s.contains("(A;OICI;FA;;;SY)"));
        assert!(s.contains("(A;OICI;FA;;;BA)"));
        assert!(s.contains("FRFX;;;BU)"));
        assert!(!s.contains(";GA;;;WD)"));
    }
}
