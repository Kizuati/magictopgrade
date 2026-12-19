//! The topgrade 18.0.0 step vocabulary — the config key surface for `[steps]`.
//!
//! Captured verbatim from the `--disable` `possible values` of the installed
//! `topgrade 18.0.0` binary (see `docs/topgrade-steps.md` §1). This list is a
//! *value check* on top level of the translation layer: a `[steps]` key that is
//! not in this list is a hard error.

/// All 188 step names accepted by `topgrade 18.0.0`'s `--disable` / `--only` / `--yes`.
pub const STEP_NAMES: &[&str] = &[
    "am", "adless", "android_studio", "antigravity", "antigravity_cli", "antigravity_ide",
    "app_man", "app_manager", "aqua", "asdf", "atom", "atuin", "audit", "auto_cpufreq", "bin",
    "bob", "brew_cask", "brew_formula", "bun", "bun_packages", "cargo", "certbot", "chezmoi",
    "chocolatey", "choosenim", "cinnamon_spices", "clam_av_db", "claude_code",
    "claude_code_plugins", "codex", "colima", "composer", "conda", "config_update", "containers",
    "cpak", "crowdsec_hub", "cursor", "cursor_agent", "custom_commands", "deb_get", "deno",
    "distrobox", "dkp_pacman", "dms_plugins", "dotnet", "elan", "emacs", "falconf", "firmware",
    "flatpak", "flutter", "fossil", "gcloud", "gearlever", "gem", "getnf", "ghcup", "git_repos",
    "github_cli_extensions", "github_cli_skills", "gnome_shell_extensions", "go", "guix",
    "haxelib", "helix", "helix_db", "helm", "hermes_agent", "home_manager", "hyprpm",
    "install_release", "jetbrains_aqua", "jetbrains_clion", "jetbrains_datagrip",
    "jetbrains_dataspell", "jetbrains_gateway", "jetbrains_goland", "jetbrains_idea",
    "jetbrains_mps", "jetbrains_phpstorm", "jetbrains_pycharm", "jetbrains_rider",
    "jetbrains_rubymine", "jetbrains_rustrover", "jetbrains_toolbox", "jetbrains_webstorm",
    "jetpack", "julia", "juliaup", "kakoune", "krew", "lensfun", "lerd", "lucid_link", "lure",
    "macports", "mamba", "mandb", "mas", "maza", "micro", "microsoft_office", "microsoft_store",
    "miktex", "mise", "myrepos", "nix", "nix_helper", "node", "ollama", "opam", "opencode",
    "pacdef", "pacstall", "pearl", "pi", "pip3", "pip_review", "pip_review_local", "pipupgrade",
    "pipx", "pipxu", "pixi", "pkg", "pkgfile", "pkgin", "pkgit", "platformio_core", "pnpm",
    "poetry", "powershell", "pre_commit_gc", "protonplus", "protonup", "pyenv", "raco", "rcm",
    "remotes", "restarts", "rtcl", "ruby_gems", "rustup", "rye", "scoop", "sdkman", "self_update",
    "sera", "sheldon", "shell", "skills", "snap", "soar", "sparkle", "spicetify", "stack", "stew",
    "system", "tailscale", "tldr", "tlmgr", "tmux", "toolbx", "tpack", "typst", "uv", "vagrant",
    "vcpkg", "vim", "vite_plus", "volta_packages", "vscode", "vscode_insiders", "vscodium",
    "vscodium_insiders", "waydroid", "windsurf", "winget", "wsl", "wsl_update", "xcodes", "yadm",
    "yarn", "yazi", "zed", "zerobrew", "zigup", "zvm",
];

/// Steps the orchestrator always adds to `disable` in every generated config.
///
/// - `system`: excluded from topgrade by DESIGN.md §3.1 (driven directly).
/// - `restarts`: keeps "reboot pending" from firing before housekeeping completes
///   (DESIGN.md §9).
/// - `self_update`: a pinned deployment must not let topgrade drift its own version
///   (AGENTS.md: "pin a topgrade version").
pub const ALWAYS_DISABLED: &[&str] = &["system", "restarts", "self_update"];

/// Steps that need elevation (machine-wide installers). Everything else is
/// PerUser for the MVP; `always_disabled` wins over this.
const PRIVILEGED_STEPS: &[&str] = &["chocolatey", "winget", "microsoft_store"];

/// Which phase a step runs in. `session` uses this to build a per-phase
/// `disable` list: every step not enabled in `[steps]`, plus every step whose
/// classification is not this phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepPhase {
    PerUser,
    Privileged,
    /// Reserved for the Phase 3 system-phase driver; topgrade never runs it.
    #[allow(dead_code)]
    System,
    AlwaysDisabled,
}

/// Classify one of the 188 step names (MVP: always-disabled, then privileged,
/// then everything else PerUser). Unknown names are PerUser — harmless, they
/// are skipped at runtime.
pub fn phase(step: &str) -> StepPhase {
    if ALWAYS_DISABLED.contains(&step) {
        StepPhase::AlwaysDisabled
    } else if PRIVILEGED_STEPS.contains(&step) {
        StepPhase::Privileged
    } else {
        StepPhase::PerUser
    }
}

/// Whether `name` is one of the 188 topgrade step names.
pub fn is_known_step(name: &str) -> bool {
    STEP_NAMES.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vocabulary_size_is_188() {
        assert_eq!(STEP_NAMES.len(), 188, "docs/topgrade-steps.md §1 says 188 names");
    }

    #[test]
    fn always_disabled_are_known_steps() {
        for s in ALWAYS_DISABLED {
            assert!(is_known_step(s), "{s} is not in the vocabulary");
        }
    }

    #[test]
    fn every_step_has_a_classification_and_always_disabled_is_reserved() {
        for s in STEP_NAMES {
            if ALWAYS_DISABLED.contains(s) {
                assert_eq!(phase(s), StepPhase::AlwaysDisabled, "{s}");
            } else {
                assert_ne!(phase(s), StepPhase::AlwaysDisabled, "{s}");
            }
        }
        assert_eq!(phase("chocolatey"), StepPhase::Privileged);
        assert_eq!(phase("winget"), StepPhase::Privileged);
        assert_eq!(phase("microsoft_store"), StepPhase::Privileged);
        assert_eq!(phase("cargo"), StepPhase::PerUser);
        assert_eq!(phase("not_a_step"), StepPhase::PerUser);
    }

    #[test]
    fn npm_is_not_a_step_but_node_is() {
        assert!(!is_known_step("npm"));
        assert!(is_known_step("node"));
    }
}
