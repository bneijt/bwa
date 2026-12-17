use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{BwaError, Result};
use crate::mounts::SpecialMount;
use crate::plan::RunPlan;

const DEFAULT_SEARCH_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

pub fn find_bwrap(host: &BTreeMap<OsString, OsString>, cwd: &Path) -> Result<PathBuf> {
    find_executable(OsStr::new("bwrap"), host, cwd)?
        .ok_or_else(|| BwaError::config("bubblewrap executable 'bwrap' was not found in PATH"))
}

/// Resolve the exact host file that would be executed. A name containing a
/// slash is used directly; otherwise PATH is searched with empty and relative
/// entries interpreted relative to the host working directory.
pub fn find_executable(
    program: &OsStr,
    host: &BTreeMap<OsString, OsString>,
    cwd: &Path,
) -> Result<Option<PathBuf>> {
    if program.as_bytes().contains(&b'/') {
        let path = Path::new(program);
        let candidate = if path.is_absolute() {
            path.to_path_buf()
        } else {
            cwd.join(path)
        };
        return candidate_executable(&candidate);
    }

    let path_value = host.get(OsStr::new("PATH"));
    let search: Vec<PathBuf> = match path_value {
        Some(value) => std::env::split_paths(value).collect(),
        None => std::env::split_paths(OsStr::new(DEFAULT_SEARCH_PATH)).collect(),
    };

    for directory in search {
        let base = if directory.as_os_str().is_empty() {
            cwd.to_path_buf()
        } else if directory.is_absolute() {
            directory
        } else {
            cwd.join(directory)
        };
        if let Some(found) = candidate_executable(&base.join(program))? {
            return Ok(Some(found));
        }
    }

    Ok(None)
}

fn candidate_executable(candidate: &Path) -> Result<Option<PathBuf>> {
    let metadata = match fs::metadata(candidate) {
        Ok(metadata) => metadata,
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::NotFound
                    | std::io::ErrorKind::PermissionDenied
                    | std::io::ErrorKind::NotADirectory
            ) =>
        {
            return Ok(None);
        }
        Err(error) => {
            return Err(BwaError::config(format!(
                "cannot inspect '{}': {error}",
                candidate.display()
            )));
        }
    };

    if !metadata.is_file() || metadata.permissions().mode() & 0o111 == 0 {
        return Ok(None);
    }

    match fs::canonicalize(candidate) {
        Ok(path) => Ok(Some(path)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(BwaError::config(format!(
            "cannot resolve executable '{}': {error}",
            candidate.display()
        ))),
    }
}

pub fn bwrap_args(plan: &RunPlan) -> Vec<OsString> {
    let mut args = Vec::new();
    for flag in [
        "--unshare-user",
        "--unshare-pid",
        "--unshare-ipc",
        "--unshare-uts",
    ] {
        args.push(OsString::from(flag));
    }
    if !plan.network {
        args.push(OsString::from("--unshare-net"));
    }
    args.push(OsString::from("--die-with-parent"));
    args.push(OsString::from("--clearenv"));

    for mount in &plan.mounts.baseline_ro {
        push_ro_bind(&mut args, &mount.source, &mount.dest);
    }
    for mount in &plan.mounts.special {
        match mount {
            SpecialMount::Proc(dest) => {
                args.push(OsString::from("--proc"));
                args.push(dest.as_os_str().to_os_string());
            }
            SpecialMount::Dev(dest) => {
                args.push(OsString::from("--dev"));
                args.push(dest.as_os_str().to_os_string());
            }
            SpecialMount::Tmpfs(dest) => {
                args.push(OsString::from("--tmpfs"));
                args.push(dest.as_os_str().to_os_string());
            }
        }
    }
    for mount in &plan.mounts.readable {
        push_ro_bind(&mut args, &mount.source, &mount.dest);
    }
    for mount in &plan.mounts.executable_ro {
        push_ro_bind(&mut args, &mount.source, &mount.dest);
    }
    for mount in &plan.mounts.writable {
        args.push(OsString::from("--bind"));
        args.push(mount.source.as_os_str().to_os_string());
        args.push(mount.dest.as_os_str().to_os_string());
    }

    for (name, value) in &plan.env.vars {
        args.push(OsString::from("--setenv"));
        args.push(name.clone());
        args.push(value.clone());
    }

    args.push(OsString::from("--chdir"));
    args.push(plan.workdir.as_os_str().to_os_string());
    args.push(OsString::from("--argv0"));
    args.push(plan.original_program.clone());
    args.push(OsString::from("--"));
    args.push(plan.program.as_os_str().to_os_string());
    args.extend(plan.args.iter().cloned());

    args
}

fn push_ro_bind(args: &mut Vec<OsString>, source: &Path, dest: &Path) {
    args.push(OsString::from("--ro-bind"));
    args.push(source.as_os_str().to_os_string());
    args.push(dest.as_os_str().to_os_string());
}

pub fn run(plan: &RunPlan, bwrap: &Path) -> Result<()> {
    let args = bwrap_args(plan);
    close_inherited_fds()?;
    let error = Command::new(bwrap)
        .args(&args)
        .env_clear()
        .current_dir("/")
        .exec();
    Err(BwaError::config(format!(
        "failed to execute bubblewrap '{}': {error}",
        bwrap.display()
    )))
}

/// The sandboxed command must not inherit arbitrary descriptors from the
/// harness. bwrap deliberately passes non-stdio descriptors through, so close
/// everything above stderr; bwa's interface only uses stdin, stdout, and stderr.
fn close_inherited_fds() -> Result<()> {
    let closed = unsafe { libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, 0u32) };
    if closed == 0 {
        return Ok(());
    }

    // close_range needs Linux 5.9 and may be blocked by an outer sandbox.
    // Enumerate the process's descriptors instead. Dropping the directory
    // handle before closing the collected numbers avoids closing and then
    // reusing a descriptor during the scan.
    let entries = fs::read_dir("/proc/self/fd").map_err(|error| {
        BwaError::config(format!(
            "cannot enumerate inherited file descriptors to close them: {error}"
        ))
    })?;
    let mut to_close = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| {
            BwaError::config(format!(
                "cannot enumerate inherited file descriptors to close them: {error}"
            ))
        })?;
        if let Some(name) = entry.file_name().to_str() {
            if let Ok(fd) = name.parse::<i32>() {
                if fd > 2 {
                    to_close.push(fd);
                }
            }
        }
    }

    for fd in to_close {
        if unsafe { libc::close(fd) } != 0 {
            let error = io::Error::last_os_error();
            if !matches!(error.raw_os_error(), Some(libc::EBADF) | Some(libc::EINTR)) {
                return Err(BwaError::config(format!(
                    "cannot close inherited file descriptor {fd}: {error}"
                )));
            }
        }
    }
    Ok(())
}
