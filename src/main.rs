mod cli;
mod config;
mod env;
mod error;
mod exec;
mod mounts;
mod plan;
mod render;
mod selection;
mod util;

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io::{self, Write};
use std::process;

use cli::Mode;
use error::{BwaError, Result};

fn main() {
    match run() {
        Ok(0) => {}
        Ok(code) => process::exit(code),
        Err(error) => {
            eprintln!("bwa: {error}");
            process::exit(error.exit_code());
        }
    }
}

fn run() -> Result<i32> {
    let cli = cli::parse(std::env::args_os().skip(1))?;

    match cli.mode {
        Mode::Help => {
            write_stdout(cli::HELP.as_bytes())?;
            Ok(0)
        }
        Mode::Version => {
            let version = format!("bwa {}\n", env!("CARGO_PKG_VERSION"));
            write_stdout(version.as_bytes())?;
            Ok(0)
        }
        Mode::CheckConfig => {
            let config_root = config::config_root()?;
            let summary = config::validate_config_tree(&config_root)?;
            for error in &summary.errors {
                eprintln!("bwa: {error}");
            }
            if summary.errors.is_empty() {
                println!(
                    "configuration is valid: {} file(s) checked under {}",
                    summary.files,
                    config_root.display()
                );
                Ok(0)
            } else {
                eprintln!(
                    "bwa: configuration check failed with {} error(s) in {} file(s)",
                    summary.errors.len(),
                    summary.files
                );
                Ok(2)
            }
        }
        Mode::Run | Mode::DryRun | Mode::Explain => {
            let host_env: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
            let config_root = config::config_root()?;
            let cwd = std::env::current_dir().map_err(|error| {
                BwaError::config(format!("cannot determine the current directory: {error}"))
            })?;
            let run_plan = plan::build(
                &config_root,
                &cli.command,
                cli.fallback.as_deref(),
                &host_env,
                &cwd,
            )?;

            match cli.mode {
                Mode::Explain => {
                    let text = render::explain(&run_plan);
                    write_stdout(text.as_bytes())?;
                    Ok(0)
                }
                Mode::DryRun => {
                    let bwrap = exec::find_bwrap(&host_env, &cwd)?;
                    let args = exec::bwrap_args(&run_plan);
                    render::print_dry_run(&bwrap, &args)?;
                    Ok(0)
                }
                Mode::Run => {
                    let bwrap = exec::find_bwrap(&host_env, &cwd)?;
                    exec::run(&run_plan, &bwrap)?;
                    Ok(0)
                }
                Mode::Help | Mode::Version | Mode::CheckConfig => unreachable!(),
            }
        }
    }
}

fn write_stdout(bytes: &[u8]) -> Result<()> {
    let mut stdout = io::stdout().lock();
    stdout
        .write_all(bytes)
        .and_then(|()| stdout.flush())
        .map_err(|error| BwaError::config(format!("cannot write output: {error}")))
}
