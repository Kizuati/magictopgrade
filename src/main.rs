//! magictopgrade — Windows/macOS wrapper around topgrade.
//!
//! Phase 2 (Core): phase model + gated runner, journal / run-ID / boot-ID,
//! single-instance lock, recovery entry point, dry-run, `--json` output.
//!
//! macOS paths are `#[cfg(target_os = "macos")]` stubs (soon-or-later) and are
//! never compiled on Windows.

mod bootid;
mod config;
#[cfg(windows)]
#[allow(dead_code)]
mod helper_client;
mod housekeeping;
// The system phase runs inside the helper binary; the main bin only carries
// it for shared tests, so allow the unused-code lint there.
#[allow(dead_code)]
mod system;
mod journal;
mod lock;
mod orchestrator;
mod phases;
#[allow(dead_code)]
mod pipe;
#[allow(dead_code)]
mod poison;
#[allow(dead_code)]
mod service;
#[cfg(test)]
mod testutil;
mod topgrade;
mod vocab;

use clap::{Parser, Subcommand};
use std::path::PathBuf;

use phases::Phase;

#[derive(Parser, Debug)]
#[command(
    name = "magictopgrade",
    about = "Updates everything it can at login — zero prompts, ordered phases, journaled recovery",
    version
)]
struct Cli {
    /// Print what each phase would do; no topgrade execution, no waiting.
    #[arg(long, global = true)]
    dry_run: bool,

    /// Machine-readable run output.
    #[arg(long, global = true)]
    json: bool,

    /// Alternative config file.
    #[arg(long, global = true)]
    config: Option<PathBuf>,

    /// State directory for generated topgrade configs (default: alongside logs).
    #[arg(long, global = true)]
    state_dir: Option<PathBuf>,

    /// Named pipe for the elevation helper (tests override this).
    #[arg(long, global = true)]
    helper_pipe: Option<String>,

    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Do the whole update run (what the startup task calls).
    Run,
    /// Run one phase in this process (internal, hidden — spawned by `run`).
    #[command(hide = true)]
    RunPhase {
        /// per_user | privileged | housekeeping | system
        phase: String,
    },
    /// Validate the config and exit 0/nonzero.
    Config {
        #[command(subcommand)]
        sub: ConfigCmd,
    },
    /// Print the last run's journal summary.
    Status,
    /// Manage the Windows elevation helper service (run elevated).
    Service {
        #[command(subcommand)]
        sub: ServiceCmd,
    },
}

#[derive(Subcommand, Debug)]
enum ServiceCmd {
    /// Register the helper service and start it (requires elevation).
    Install {
        /// Helper executable path to register (default: sibling of this binary).
        #[arg(long)]
        helper_exe: Option<PathBuf>,
        /// Use automatic (boot) start instead of demand start.
        #[arg(long)]
        auto: bool,
    },
    /// Stop and remove the helper service (requires elevation).
    Uninstall,
    /// Show whether the helper service is installed and its state.
    Status,
}

#[derive(Subcommand, Debug)]
enum ConfigCmd {
    /// Validate the config file.
    Check {
        /// Print the default generated config to stdout and exit 0 (does not read or write any file).
        #[arg(long)]
        print_default: bool,
    },
}

fn main() {
    let cli = Cli::parse();
    let code = dispatch(cli);
    std::process::exit(code);
}

fn dispatch(cli: Cli) -> i32 {
    // Resolve the config path.
    let config_path = match &cli.config {
        Some(p) => p.clone(),
        None => match config::config_path() {
            Ok(p) => p,
            Err(e) => {
                eprintln!("cannot resolve config path: {e}");
                return 1;
            }
        },
    };

    // `config check` only validates; it must not create a config file.
    // `--print-default` prints the generated default and touches nothing.
    if let Some(Cmd::Config { sub }) = &cli.command {
        let print_default = match sub {
            ConfigCmd::Check { print_default } => *print_default,
        };
        if print_default {
            match config::default_toml() {
                Ok(text) => {
                    print!("{text}");
                    return 0;
                }
                Err(e) => {
                    eprintln!("error: cannot serialize default config: {e}");
                    return 1;
                }
            }
        }
        return match config::load_from(&config_path) {
            Ok(cfg) => {
                println!("config OK: {}", config_path.display());
                let dir = config::expand_path(&cfg.log_dir);
                println!("log_dir: {}", dir.display());
                0
            }
            Err(e) => {
                eprintln!("config error: {e}");
                1
            }
        };
    }

    // Load or generate the config on first run.
    let config = match config::load_or_create(&config_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("config error: {e}");
            return 1;
        }
    };

    let log_dir = config::expand_path(&config.log_dir);
    if let Err(e) = config::check_writable(&log_dir) {
        eprintln!("{e}");
        return 1;
    }
    let state_dir = cli
        .state_dir
        .clone()
        .unwrap_or_else(|| log_dir.parent().map(|p| p.join("state")).unwrap_or_else(|| log_dir.clone()));

    // Resolve topgrade and check the pinned version at startup (warn only).
    // In a dry run, do not execute anything — not even `--version`.
    let topgrade_bin = match topgrade::resolve_topgrade() {
        Ok(b) => {
            if !cli.dry_run {
                if let Some(warn) = topgrade::check_version(&b) {
                    eprintln!("warning: {warn}");
                }
            }
            Some(b)
        }
        Err(e) => {
            eprintln!("warning: {e}");
            None
        }
    };

    let helper_pipe = cli.helper_pipe.clone().unwrap_or_else(|| {
        #[cfg(windows)]
        {
            helper_client::default_pipe()
        }
        #[cfg(not(windows))]
        {
            pipe::DEFAULT_PIPE.to_string()
        }
    });
    let ctx = orchestrator::Ctx::new(
        config,
        config_path,
        log_dir,
        state_dir,
        topgrade_bin,
        topgrade::DEFAULT_TIMEOUT,
        cli.dry_run,
    );
    let ctx = orchestrator::Ctx { helper_pipe, ..ctx };

    match cli.command {
        Some(Cmd::Run) | None => {
            let outcome = orchestrator::run_all(&ctx, cli.json);
            if cli.json {
                // Already printed by run_all.
                0
            } else {
                println!("status: {}", outcome.status);
                for p in &outcome.phases {
                    println!("  {:<12} {}", p.phase, p.status);
                }
                if outcome.status == "complete" || outcome.status == "skipped" { 0 } else { 1 }
            }
        }
        Some(Cmd::RunPhase { phase }) => match Phase::parse(&phase) {
            Some(p) => orchestrator::run_single_phase(&ctx, p),
            None => {
                eprintln!("unknown phase: {phase}");
                2
            }
        },
        Some(Cmd::Config { .. }) => 0, // handled above
        Some(Cmd::Status) => orchestrator::print_status(&ctx.log_dir),
        Some(Cmd::Service { sub }) => run_service_cmd(sub),
    }
}

/// The service helper binary name registered with the SCM.
const HELPER_SERVICE_NAME: &str = "magictopgrade-helper";

fn run_service_cmd(sub: ServiceCmd) -> i32 {
    #[cfg(not(windows))]
    {
        let _ = sub;
        eprintln!("service management is Windows-only in Phase 3");
        return 1;
    }
    #[cfg(windows)]
    match sub {
        ServiceCmd::Install { helper_exe, auto } => {
            if !service::is_elevated() {
                eprintln!(
                    "error: installing the helper service requires an elevated (Administrator) prompt.\n\
                     Nothing was changed. Open PowerShell as Administrator and run the same command again."
                );
                return 1;
            }
            let helper = match helper_exe {
                Some(p) => p,
                None => match std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("magictopgrade-helper.exe"))) {
                    Some(p) => p,
                    None => {
                        eprintln!("error: cannot locate magictopgrade-helper.exe next to this binary; pass --helper-exe <path>");
                        return 1;
                    }
                },
            };
            if !helper.is_file() {
                eprintln!("error: helper executable not found: {}", helper.display());
                return 1;
            }
            // 1. Record the interactive user's SID for the pipe ACL and per-connection check.
            let sid = match service::interactive_user_sid() {
                Some(s) => s,
                None => {
                    eprintln!("error: install step 1 (resolve interactive user SID): GetShellWindow/OpenProcess/GetTokenInformation failed; nothing was changed");
                    return 1;
                }
            };
            let sid_str = match service::Sid::as_string(&sid) {
                Some(s) => s,
                None => {
                    eprintln!("error: install step 1 (convert user SID to string) failed; nothing was changed");
                    return 1;
                }
            };
            if !pipe::is_valid_user_sid(&sid_str) {
                eprintln!("error: install step 1: resolved SID {sid_str:?} is not a user-account SID; nothing was changed");
                return 1;
            }
            if let Err(e) = service::write_recorded_sid(&sid_str) {
                eprintln!("error: install step 2 (record UserSid in registry): {e}; nothing was changed");
                return 1;
            }
            // 2. Service-owned ProgramData directory + ACL (SYSTEM/Administrators full, Users read-only).
            let pd = service::program_data_dir();
            if let Err(e) = service::ensure_program_data_dir(&pd) {
                eprintln!("error: install step 3 (create {} and set its ACL): {e}", pd.display());
                return 1;
            }
            // 3. Copy the user config into the service-owned config path.
            let svc_cfg = pd.join("config.toml");
            let user_cfg = match config::config_path() {
                Ok(p) => p,
                Err(e) => {
                    eprintln!("error: install step 4 (locate user config): {e}");
                    return 1;
                }
            };
            if let Ok(bytes) = std::fs::read(&user_cfg) {
                if let Err(e) = std::fs::write(&svc_cfg, bytes) {
                    eprintln!("error: install step 4 (write {}): {e}", svc_cfg.display());
                    return 1;
                }
            } else if !svc_cfg.exists() {
                // No user config yet: generate the default service config.
                if let Err(e) = config::load_or_create(&svc_cfg) {
                    eprintln!("error: install step 4 (generate {}): {e}", svc_cfg.display());
                    return 1;
                }
            }
            // 4. Register and start the service.
            match service::install(HELPER_SERVICE_NAME, &helper.display().to_string(), auto) {
                Ok(()) => {
                    println!("service {HELPER_SERVICE_NAME} installed ({})", helper.display());
                    println!("recorded user SID: {sid_str} (HKLM\\SOFTWARE\\MagicTopgrade\\UserSid)");
                    println!("service config: {}", svc_cfg.display());
                    println!("pipe: {}", pipe::DEFAULT_PIPE);
                    0
                }
                Err(e) => {
                    eprintln!("error: install step 5 (register/start service): {e}");
                    1
                }
            }
        }
        ServiceCmd::Uninstall => {
            let mut failed = false;
            match service::uninstall(HELPER_SERVICE_NAME) {
                Ok(()) => println!("service {HELPER_SERVICE_NAME} removed"),
                Err(e) => {
                    eprintln!("error: {e}");
                    failed = true;
                }
            }
            if let Err(e) = service::delete_recorded_sid() {
                eprintln!("warning: could not remove HKLM\\SOFTWARE\\MagicTopgrade: {e}");
            }
            if failed {
                1
            } else {
                0
            }
        }
        ServiceCmd::Status => match service::status(HELPER_SERVICE_NAME) {
            Ok(Some(s)) => {
                println!("service {HELPER_SERVICE_NAME}: {s}");
                println!("pipe: {}", pipe::DEFAULT_PIPE);
                0
            }
            Ok(None) => {
                println!("service {HELPER_SERVICE_NAME}: not installed");
                0
            }
            Err(e) => {
                eprintln!("error: {e}");
                1
            }
        },
    }
}
