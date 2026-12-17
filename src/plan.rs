use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::env::{self, EnvPlan};
use crate::error::{BwaError, Result};
use crate::exec;
use crate::mounts::MountPlan;
use crate::selection::{self, Selection};

#[derive(Debug)]
pub struct RunPlan {
    pub config_root: PathBuf,
    pub selection: Selection,
    pub mounts: MountPlan,
    pub env: EnvPlan,
    pub network: bool,
    pub workdir: PathBuf,
    pub cwd_visible: bool,
    pub program: PathBuf,
    pub original_program: OsString,
    pub args: Vec<OsString>,
    pub auto_exposed_executable: bool,
}

pub fn build(
    config_root: &Path,
    command: &[OsString],
    fallback: Option<&OsStr>,
    readonly: bool,
    host_env: &BTreeMap<OsString, OsString>,
    cwd: &Path,
) -> Result<RunPlan> {
    if command.is_empty() {
        return Err(BwaError::usage("no program specified"));
    }

    let mut selection = selection::select(config_root, command, fallback)?;
    if readonly {
        let writable = std::mem::take(&mut selection.profile.writable);
        selection.profile.readable.extend(writable);
    }
    let home = host_env.get(OsStr::new("HOME")).map(PathBuf::from);

    let mut mounts = MountPlan::build(
        &selection.profile.readable,
        &selection.profile.writable,
        cwd,
        home.as_deref(),
    )?;

    let original_program = command[0].clone();
    let program = exec::find_executable(&original_program, host_env, cwd)?.ok_or_else(|| {
        BwaError::program_not_found(format!(
            "program '{}' was not found or is not executable",
            original_program.to_string_lossy()
        ))
    })?;

    let auto_exposed_executable = mounts.ensure_executable_visible(&program)?;
    let (workdir, cwd_visible) = mounts.starting_directory(cwd);
    let env_plan = env::plan(host_env, &selection.profile.env, &workdir)?;

    Ok(RunPlan {
        config_root: config_root.to_path_buf(),
        network: selection.profile.network,
        selection,
        mounts,
        env: env_plan,
        workdir,
        cwd_visible,
        program,
        original_program,
        args: command[1..].to_vec(),
        auto_exposed_executable,
    })
}
