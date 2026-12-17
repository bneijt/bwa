use std::fs;
use std::path::{Path, PathBuf};

use crate::error::{BwaError, Result};
use crate::util::{normalize_absolute, path_depth};

const SYSTEM_RO_PATHS: &[&str] = &["/usr", "/bin", "/sbin", "/lib", "/lib64"];

/// Only public or runtime-required system files. In particular there is no
/// wholesale /etc bind, no /etc/shadow, and no /etc/ld.so.preload.
const ETC_RO_PATHS: &[&str] = &[
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/nsswitch.conf",
    "/etc/passwd",
    "/etc/group",
    "/etc/resolv.conf",
    "/etc/hosts",
    "/etc/gai.conf",
    "/etc/localtime",
    "/etc/timezone",
    "/etc/terminfo",
    "/etc/alternatives",
    "/etc/ssl/certs",
    "/etc/ssl/cert.pem",
    "/etc/ssl/openssl.cnf",
    "/etc/ca-certificates",
];

#[derive(Debug, Clone)]
pub struct BindMount {
    pub source: PathBuf,
    pub dest: PathBuf,
    pub is_dir: bool,
}

#[derive(Debug, Clone)]
pub enum SpecialMount {
    Proc(PathBuf),
    Dev(PathBuf),
    Tmpfs(PathBuf),
}

#[derive(Debug, Clone)]
pub struct SkippedGrant {
    pub raw: String,
    pub dest: PathBuf,
    pub writable: bool,
}

#[derive(Debug, Clone)]
pub struct MountPlan {
    pub baseline_ro: Vec<BindMount>,
    pub special: Vec<SpecialMount>,
    pub readable: Vec<BindMount>,
    pub executable_ro: Vec<BindMount>,
    pub writable: Vec<BindMount>,
    pub skipped: Vec<SkippedGrant>,
}

impl MountPlan {
    pub fn build(
        readable: &[String],
        writable: &[String],
        cwd: &Path,
        home: Option<&Path>,
    ) -> Result<Self> {
        let mut baseline_ro = Vec::new();
        for raw in SYSTEM_RO_PATHS.iter().chain(ETC_RO_PATHS) {
            let dest = PathBuf::from(raw);
            if let Some((source, is_dir)) = existing_source(&dest, raw)? {
                baseline_ro.push(BindMount {
                    source,
                    dest,
                    is_dir,
                });
            }
        }
        baseline_ro.sort_by_key(|mount| path_depth(&mount.dest));

        let (readable, mut skipped) = plan_grants(readable, cwd, home, false)?;
        let (writable, more_skipped) = plan_grants(writable, cwd, home, true)?;
        skipped.extend(more_skipped);

        Ok(Self {
            baseline_ro,
            special: vec![
                SpecialMount::Proc(PathBuf::from("/proc")),
                SpecialMount::Dev(PathBuf::from("/dev")),
                SpecialMount::Tmpfs(PathBuf::from("/tmp")),
            ],
            readable,
            executable_ro: Vec::new(),
            writable,
            skipped,
        })
    }

    /// A host path is visible only when a host bind exposes it or an ancestor.
    /// Private /tmp, /proc, /dev, and synthesized parent directories do not
    /// count: those do not contain the caller's directory.
    pub fn host_path_visible(&self, path: &Path, want_directory: bool) -> bool {
        self.baseline_ro
            .iter()
            .chain(&self.readable)
            .chain(&self.executable_ro)
            .chain(&self.writable)
            .any(|mount| {
                if path == mount.dest {
                    !want_directory || mount.is_dir
                } else {
                    mount.is_dir && path.starts_with(&mount.dest)
                }
            })
    }

    pub fn starting_directory(&self, cwd: &Path) -> (PathBuf, bool) {
        if cwd == Path::new("/") || self.host_path_visible(cwd, true) {
            (cwd.to_path_buf(), true)
        } else {
            (PathBuf::from("/"), false)
        }
    }

    /// The program must be executable inside the sandbox. If no existing mount
    /// exposes it, grant exactly its canonical file, read-only.
    pub fn ensure_executable_visible(&mut self, executable: &Path) -> Result<bool> {
        if self.host_path_visible(executable, false) {
            return Ok(false);
        }
        let metadata = fs::metadata(executable).map_err(|error| {
            BwaError::config(format!(
                "cannot inspect executable '{}': {error}",
                executable.display()
            ))
        })?;
        if !metadata.is_file() {
            return Err(BwaError::config(format!(
                "resolved program '{}' is not a regular file",
                executable.display()
            )));
        }
        self.executable_ro.push(BindMount {
            source: executable.to_path_buf(),
            dest: executable.to_path_buf(),
            is_dir: false,
        });
        Ok(true)
    }
}

fn plan_grants(
    values: &[String],
    cwd: &Path,
    home: Option<&Path>,
    writable: bool,
) -> Result<(Vec<BindMount>, Vec<SkippedGrant>)> {
    let mut mounts = Vec::new();
    let mut skipped = Vec::new();

    for raw in values {
        let dest = destination(raw, cwd, home)?;
        match existing_source(&dest, raw)? {
            Some((source, is_dir)) => mounts.push(BindMount {
                source,
                dest,
                is_dir,
            }),
            None => skipped.push(SkippedGrant {
                raw: raw.clone(),
                dest,
                writable,
            }),
        }
    }

    mounts.sort_by_key(|mount| path_depth(&mount.dest));
    Ok((mounts, skipped))
}

fn destination(raw: &str, cwd: &Path, home: Option<&Path>) -> Result<PathBuf> {
    if raw.is_empty() {
        return Err(BwaError::config("path grant cannot be empty"));
    }
    if raw.contains('\0') {
        return Err(BwaError::config(format!(
            "path grant '{raw}' cannot contain NUL"
        )));
    }

    let expanded = if raw == "~" {
        absolute_home(home)?.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/") {
        absolute_home(home)?.join(rest)
    } else if raw.starts_with('~') {
        return Err(BwaError::config(format!(
            "unsupported home expansion in path grant '{raw}'; use '~' or '~/'"
        )));
    } else {
        let path = Path::new(raw);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            cwd.join(path)
        }
    };

    if !expanded.is_absolute() {
        return Err(BwaError::config(format!(
            "path grant '{raw}' did not resolve to an absolute path"
        )));
    }
    Ok(normalize_absolute(&expanded))
}

fn absolute_home(home: Option<&Path>) -> Result<&Path> {
    let Some(home) = home else {
        return Err(BwaError::config("path grant uses '~' but HOME is not set"));
    };
    if !home.is_absolute() {
        return Err(BwaError::config(format!(
            "path grant uses '~' but HOME is not absolute: '{}'",
            home.display()
        )));
    }
    Ok(home)
}

fn existing_source(dest: &Path, label: &str) -> Result<Option<(PathBuf, bool)>> {
    match fs::canonicalize(dest) {
        Ok(source) => {
            let metadata = fs::metadata(&source).map_err(|error| {
                BwaError::config(format!(
                    "cannot inspect path '{label}' at '{}': {error}",
                    dest.display()
                ))
            })?;
            Ok(Some((source, metadata.is_dir())))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(BwaError::config(format!(
            "cannot resolve path '{label}' at '{}': {error}",
            dest.display()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn missing_grants_are_skipped_and_visible_paths_are_tracked() {
        let temp = tempdir().unwrap();
        let home = temp.path().join("home");
        let cwd = temp.path().join("work");
        fs::create_dir_all(home.join(".ssh")).unwrap();
        fs::create_dir_all(cwd.join("writable")).unwrap();
        fs::write(cwd.join("README"), "hello").unwrap();

        let mut plan = MountPlan::build(
            &[".".into(), "~/.ssh".into(), "does-not-exist".into()],
            &["writable".into()],
            &cwd,
            Some(&home),
        )
        .unwrap();

        assert_eq!(plan.skipped.len(), 1);
        assert_eq!(plan.skipped[0].raw, "does-not-exist");
        assert_eq!(plan.skipped[0].dest, cwd.join("does-not-exist"));
        assert!(plan.host_path_visible(&cwd, true));
        assert!(plan.host_path_visible(&home.join(".ssh"), true));
        assert!(plan.host_path_visible(&cwd.join("writable"), true));
        assert!(!plan.host_path_visible(&home, true));

        let (workdir, visible) = plan.starting_directory(&cwd);
        assert_eq!(workdir, cwd);
        assert!(visible);

        let outside = temp.path().join("outside-program");
        fs::write(&outside, "#!/bin/sh\n").unwrap();
        assert!(plan.ensure_executable_visible(&outside).unwrap());
        assert!(plan.host_path_visible(&outside, false));
        assert!(!plan.ensure_executable_visible(&outside).unwrap());
    }

    #[test]
    fn hidden_cwd_falls_back_to_root_but_private_tmp_does_not_count() {
        let temp = tempdir().unwrap();
        let home = temp.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let cwd = temp.path().join("work");
        fs::create_dir_all(&cwd).unwrap();

        let plan = MountPlan::build(&[], &[], &cwd, Some(&home)).unwrap();
        let (workdir, visible) = plan.starting_directory(&cwd);
        assert_eq!(workdir, Path::new("/"));
        assert!(!visible);
    }

    #[test]
    fn mount_lists_put_parents_before_children() {
        let temp = tempdir().unwrap();
        let cwd = temp.path().join("work");
        fs::create_dir_all(cwd.join("a/b")).unwrap();
        let home = temp.path().join("home");
        fs::create_dir_all(&home).unwrap();

        let plan = MountPlan::build(
            &["a/b".into(), "a".into()],
            &["a/b".into(), "a".into()],
            &cwd,
            Some(&home),
        )
        .unwrap();

        let readable: Vec<_> = plan.readable.iter().map(|mount| &mount.dest).collect();
        assert_eq!(readable, vec![&cwd.join("a"), &cwd.join("a/b")]);
        let writable: Vec<_> = plan.writable.iter().map(|mount| &mount.dest).collect();
        assert_eq!(writable, vec![&cwd.join("a"), &cwd.join("a/b")]);
    }

    #[test]
    fn tilde_expansion_only_uses_home() {
        let cwd = Path::new("/some/cwd");
        let home = Path::new("/home/tester");
        assert_eq!(
            destination("~/.ssh", cwd, Some(home)).unwrap(),
            PathBuf::from("/home/tester/.ssh")
        );
        assert_eq!(
            destination("rel/../x", cwd, Some(home)).unwrap(),
            PathBuf::from("/some/cwd/x")
        );
        assert!(destination("~someone/x", cwd, Some(home)).is_err());
    }
}
