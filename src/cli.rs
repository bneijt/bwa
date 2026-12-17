use std::ffi::OsString;

use clap::error::ErrorKind;
use clap::{Arg, ArgAction, Command};

use crate::util::is_literal_component;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Run,
    DryRun,
    Explain,
    CheckConfig,
    Init,
}

#[derive(Debug)]
pub struct Cli {
    pub mode: Mode,
    pub fallback: Option<OsString>,
    pub readonly: bool,
    pub command: Vec<OsString>,
}

pub fn parse(
    args: impl IntoIterator<Item = OsString>,
) -> std::result::Result<Cli, clap::Error> {
    let mut command = cli_command();
    let matches = command.try_get_matches_from_mut(
        std::iter::once(OsString::from("bwa")).chain(args),
    )?;

    let fallback = matches.get_one::<OsString>("fallback").cloned();
    if let Some(name) = &fallback {
        if !is_literal_component(name) {
            return Err(command.error(
                ErrorKind::ValueValidation,
                format!(
                    "invalid fallback name '{}': it must be one path component, not '.' or '..'",
                    name.to_string_lossy()
                ),
            ));
        }
    }

    let readonly = matches.get_flag("readonly");
    let dry_run = matches.get_flag("dry-run");
    let explain = matches.get_flag("explain");
    let check_config = matches.get_flag("check-config");
    let init = matches.get_flag("init");
    let command = matches
        .get_many::<OsString>("program")
        .map(|values| values.cloned().collect::<Vec<_>>())
        .unwrap_or_default();

    if check_config {
        return Ok(Cli {
            mode: Mode::CheckConfig,
            fallback: None,
            readonly: false,
            command: Vec::new(),
        });
    }
    if init {
        return Ok(Cli {
            mode: Mode::Init,
            fallback: None,
            readonly: false,
            command: Vec::new(),
        });
    }

    let mode = if dry_run {
        Mode::DryRun
    } else if explain {
        Mode::Explain
    } else {
        Mode::Run
    };

    Ok(Cli {
        mode,
        fallback,
        readonly,
        command,
    })
}

fn cli_command() -> Command {
    Command::new("bwa")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Run a command inside a bubblewrap sandbox selected by its prefix")
        .after_help(
            "Everything after the first non-option token is passed to the command \
             unchanged.\nUse -- to end bwa's options when the program itself begins \
             with a dash.",
        )
        .arg(
            Arg::new("fallback")
                .long("fallback")
                .value_name("name")
                .value_parser(clap::value_parser!(OsString))
                .help("Use fallbacks/<name>.toml when no prefix rule matches")
                .long_help(
                    "Use fallbacks/<name>.toml when no prefix rule matches.\n\
                     To a trusted caller: place -- before untrusted arguments so \
                     the agent cannot supply this or other bwa options.",
                ),
        )
        .arg(
            Arg::new("readonly")
                .long("readonly")
                .action(ArgAction::SetTrue)
                .help("Treat all configured writable paths as read-only"),
        )
        .arg(
            Arg::new("dry-run")
                .long("dry-run")
                .action(ArgAction::SetTrue)
                .conflicts_with("explain")
                .help("Print the shell-quoted bwrap command; do not run it")
                .long_help(
                    "Print the shell-quoted bwrap command; do not run it.\n\
                     The output includes environment values.",
                ),
        )
        .arg(
            Arg::new("explain")
                .long("explain")
                .action(ArgAction::SetTrue)
                .help("Describe the selected rule, grants, and environment"),
        )
        .arg(
            Arg::new("check-config")
                .long("check-config")
                .action(ArgAction::SetTrue)
                .conflicts_with_all([
                    "fallback", "readonly", "dry-run", "explain", "init", "program",
                ])
                .help("Validate every rule and fallback, then exit"),
        )
        .arg(
            Arg::new("init")
                .long("init")
                .action(ArgAction::SetTrue)
                .conflicts_with_all([
                    "fallback",
                    "readonly",
                    "dry-run",
                    "explain",
                    "check-config",
                    "program",
                ])
                .help("Create prefixes/ and write fallbacks/default.toml, then exit"),
        )
        .arg(
            Arg::new("program")
                .value_name("program")
                .num_args(1..)
                .required_unless_present_any(["check-config", "init"])
                .trailing_var_arg(true)
                .value_parser(clap::value_parser!(OsString))
                .help("Command to run and its arguments"),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_strs(args: &[&str]) -> std::result::Result<Cli, clap::Error> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn program_options_are_passed_through() {
        let cli = parse_strs(&["--fallback=default", "git", "commit", "--help"]).unwrap();
        assert_eq!(cli.mode, Mode::Run);
        assert_eq!(cli.fallback, Some(OsString::from("default")));
        assert_eq!(
            cli.command,
            vec![
                OsString::from("git"),
                OsString::from("commit"),
                OsString::from("--help")
            ]
        );
    }

    #[test]
    fn separator_allows_dash_and_option_like_programs() {
        let cli = parse_strs(&["--", "--check-config", "--dry-run"]).unwrap();
        assert_eq!(cli.mode, Mode::Run);
        assert_eq!(
            cli.command,
            vec![
                OsString::from("--check-config"),
                OsString::from("--dry-run")
            ]
        );
    }

    #[test]
    fn fallback_value_must_be_a_component() {
        assert!(parse_strs(&["--fallback=../escape", "git"]).is_err());
        assert!(parse_strs(&["--fallback", "default", "git"]).is_ok());
    }

    #[test]
    fn readonly_is_a_bwa_option_only_before_the_program() {
        let cli = parse_strs(&["--readonly", "git", "status"]).unwrap();
        assert!(cli.readonly);
        assert_eq!(cli.mode, Mode::Run);

        let cli = parse_strs(&["--", "--readonly"]).unwrap();
        assert!(!cli.readonly);
        assert_eq!(cli.command, vec![OsString::from("--readonly")]);
        assert!(parse_strs(&["--check-config", "--readonly"]).is_err());
    }

    #[test]
    fn init_is_standalone() {
        assert_eq!(parse_strs(&["--init"]).unwrap().mode, Mode::Init);
        assert!(parse_strs(&["--init", "git"]).is_err());
        assert!(parse_strs(&["--init", "--check-config"]).is_err());
        assert!(parse_strs(&["--init", "--fallback=default"]).is_err());
        assert!(parse_strs(&["--", "--init"]).unwrap().mode == Mode::Run);
    }

    #[test]
    fn check_config_is_standalone() {
        assert_eq!(
            parse_strs(&["--check-config"]).unwrap().mode,
            Mode::CheckConfig
        );
        assert!(parse_strs(&["--check-config", "git"]).is_err());
        assert!(parse_strs(&["--check-config", "--dry-run"]).is_err());
        assert!(parse_strs(&["--check-config", "--fallback=default"]).is_err());
    }

    #[test]
    fn modes_conflict_or_require_a_command() {
        assert!(parse_strs(&["--dry-run", "--explain", "git"]).is_err());
        assert!(parse_strs(&["--dry-run"]).is_err());
        assert!(parse_strs(&["--unknown", "git"]).is_err());
    }
}
