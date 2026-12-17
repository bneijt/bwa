use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::Path;

use crate::error::{BwaError, Result};
use crate::mounts::SpecialMount;
use crate::plan::RunPlan;
use crate::selection::SelectionKind;
use crate::util::{display_lossy, shell_quote};

pub fn explain(plan: &RunPlan) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Configuration: {}", plan.config_root.display());
    let _ = writeln!(out, "Rule file: {}", plan.selection.file.display());
    match &plan.selection.kind {
        SelectionKind::Prefix { prefix } => {
            let tokens = prefix
                .iter()
                .map(|token| quoted_token(token))
                .collect::<Vec<_>>()
                .join(" ");
            let _ = writeln!(out, "Matched prefix: {tokens}");
        }
        SelectionKind::Fallback { name } => {
            let _ = writeln!(out, "Matched fallback: {}", display_lossy(name.as_os_str()));
        }
    }
    match &plan.selection.variant {
        Some(variant) => {
            let _ = writeln!(out, "Variant: {variant}");
        }
        None => {
            let _ = writeln!(out, "Variant: none");
        }
    }
    let _ = writeln!(out, "Isolation: new user, PID, IPC, and UTS namespaces");
    let _ = writeln!(
        out,
        "Network: {}",
        if plan.network {
            "enabled (shares the host network)"
        } else {
            "disabled (separate network namespace)"
        }
    );
    if plan.cwd_visible {
        let _ = writeln!(
            out,
            "Starting directory: {} (caller's directory is exposed)",
            plan.workdir.display()
        );
    } else {
        let _ = writeln!(
            out,
            "Starting directory: {} (caller's directory is not exposed)",
            plan.workdir.display()
        );
    }
    let _ = writeln!(
        out,
        "Program: {} (argv[0]: {})",
        plan.program.display(),
        display_lossy(&plan.original_program)
    );
    let _ = writeln!(
        out,
        "Executable access: {}",
        if plan.auto_exposed_executable {
            "added read-only because no rule exposed it"
        } else {
            "already exposed by a mount"
        }
    );

    let _ = writeln!(out, "Read-only baseline:");
    for mount in &plan.mounts.baseline_ro {
        write_mount(&mut out, "ro-bind", &mount.source, &mount.dest);
    }
    for mount in &plan.mounts.special {
        match mount {
            SpecialMount::Proc(dest) => {
                let _ = writeln!(out, "  proc {}", dest.display());
            }
            SpecialMount::Dev(dest) => {
                let _ = writeln!(out, "  dev {}", dest.display());
            }
            SpecialMount::Tmpfs(dest) => {
                let _ = writeln!(out, "  tmpfs {} (private)", dest.display());
            }
        }
    }

    let _ = writeln!(out, "Readable grants:");
    if plan.mounts.readable.is_empty() {
        let _ = writeln!(out, "  (none)");
    }
    for mount in &plan.mounts.readable {
        write_mount(&mut out, "ro-bind", &mount.source, &mount.dest);
    }
    if let Some(mount) = plan.mounts.executable_ro.first() {
        write_mount(&mut out, "automatic ro-bind", &mount.source, &mount.dest);
    }

    let _ = writeln!(out, "Writable grants:");
    if plan.mounts.writable.is_empty() {
        let _ = writeln!(out, "  (none)");
    }
    for mount in &plan.mounts.writable {
        write_mount(&mut out, "bind", &mount.source, &mount.dest);
    }

    if !plan.mounts.skipped.is_empty() {
        let _ = writeln!(out, "Skipped missing grants:");
        for grant in &plan.mounts.skipped {
            let mode = if grant.writable {
                "writable"
            } else {
                "readable"
            };
            let _ = writeln!(out, "  {mode} '{}' -> {}", grant.raw, grant.dest.display());
        }
    }

    let _ = writeln!(out, "Environment (final names and sources):");
    for (name, origin) in &plan.env.origins {
        let _ = writeln!(out, "  {}: {}", display_lossy(name), origin);
    }

    out
}

fn write_mount(out: &mut String, operation: &str, source: &Path, dest: &Path) {
    if source == dest {
        let _ = writeln!(out, "  {operation} {}", dest.display());
    } else {
        let _ = writeln!(
            out,
            "  {operation} {} -> {}",
            source.display(),
            dest.display()
        );
    }
}

pub fn print_dry_run(bwrap: &Path, args: &[OsString]) -> Result<()> {
    let mut line = Vec::new();
    line.extend_from_slice(&shell_quote(bwrap.as_os_str()));
    for arg in args {
        line.push(b' ');
        line.extend_from_slice(&shell_quote(arg));
    }
    line.push(b'\n');

    let mut stdout = io::stdout().lock();
    stdout
        .write_all(&line)
        .and_then(|()| stdout.flush())
        .map_err(|error| BwaError::config(format!("cannot write dry-run output: {error}")))
}

fn quoted_token(token: &OsStr) -> String {
    String::from_utf8_lossy(&shell_quote(token)).into_owned()
}
