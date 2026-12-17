use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;

use crate::error::{BwaError, Result};
use crate::util::is_literal_component;

pub const HELP: &str = "\
bwa - run a command inside a bubblewrap sandbox selected by its prefix

USAGE:
    bwa [OPTIONS] [--] <program> [args...]
    bwa --check-config
    bwa --help
    bwa --version

OPTIONS (recognized only before <program>):
    --fallback=<name>   Use fallbacks/<name>.toml when no prefix rule matches.
                        To a trusted caller: place -- before untrusted arguments
                        so the agent cannot supply this or other bwa options.
    --dry-run           Print the shell-quoted bwrap command; do not run it.
                        The output includes environment values.
    --explain           Describe the selected rule, grants, and environment.
    --check-config      Validate every rule and fallback, then exit.
    --help              Show this help.
    --version           Show the version.

Everything after the first non-option token is passed to the command unchanged.
Use -- to end bwa's options when the program itself begins with a dash.
";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Run,
    DryRun,
    Explain,
    CheckConfig,
    Help,
    Version,
}

#[derive(Debug)]
pub struct Cli {
    pub mode: Mode,
    pub fallback: Option<OsString>,
    pub command: Vec<OsString>,
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Cli> {
    let args: Vec<OsString> = args.into_iter().collect();
    let mut fallback: Option<OsString> = None;
    let mut dry_run = false;
    let mut explain = false;
    let mut check_config = false;
    let mut index = 0;

    while index < args.len() {
        let arg = &args[index];
        let bytes = arg.as_bytes();

        if bytes == b"--" {
            index += 1;
            break;
        }
        if bytes == b"--help" || bytes == b"-h" {
            return Ok(Cli {
                mode: Mode::Help,
                fallback: None,
                command: Vec::new(),
            });
        }
        if bytes == b"--version" || bytes == b"-V" {
            return Ok(Cli {
                mode: Mode::Version,
                fallback: None,
                command: Vec::new(),
            });
        }
        if bytes == b"--check-config" {
            check_config = true;
            index += 1;
            continue;
        }
        if bytes == b"--dry-run" {
            dry_run = true;
            index += 1;
            continue;
        }
        if bytes == b"--explain" {
            explain = true;
            index += 1;
            continue;
        }
        if bytes == b"--fallback" {
            let Some(value) = args.get(index + 1) else {
                return Err(BwaError::usage("--fallback requires a name"));
            };
            validate_fallback_name(value)?;
            fallback = Some(value.clone());
            index += 2;
            continue;
        }
        if let Some(rest) = bytes.strip_prefix(b"--fallback=") {
            let value = OsStr::from_bytes(rest).to_os_string();
            validate_fallback_name(&value)?;
            fallback = Some(value);
            index += 1;
            continue;
        }
        if bytes.len() > 1 && bytes[0] == b'-' {
            return Err(BwaError::usage(format!(
                "unknown option '{}'; options are recognized only before the program",
                arg.to_string_lossy()
            )));
        }

        break;
    }

    let command = args[index..].to_vec();

    if check_config {
        if !command.is_empty() || fallback.is_some() || dry_run || explain {
            return Err(BwaError::usage(
                "--check-config cannot be combined with a command or other options",
            ));
        }
        return Ok(Cli {
            mode: Mode::CheckConfig,
            fallback: None,
            command: Vec::new(),
        });
    }

    if dry_run && explain {
        return Err(BwaError::usage(
            "--dry-run and --explain cannot be used together",
        ));
    }
    if command.is_empty() {
        return Err(BwaError::usage("no program specified; try 'bwa --help'"));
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
        command,
    })
}

fn validate_fallback_name(name: &OsStr) -> Result<()> {
    if is_literal_component(name) {
        Ok(())
    } else {
        Err(BwaError::usage(format!(
            "invalid fallback name '{}': it must be one path component, not '.' or '..'",
            name.to_string_lossy()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_strs(args: &[&str]) -> Result<Cli> {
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
