use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

/// A token that can be represented as one literal directory component in the
/// prefix tree and fallback directory.
pub fn is_literal_component(value: &OsStr) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes != b"."
        && bytes != b".."
        && !bytes.contains(&b'/')
        && !bytes.contains(&0)
}

pub fn with_toml_extension(value: &OsStr) -> OsString {
    let mut name = value.to_os_string();
    name.push(".toml");
    name
}

/// Turn an already absolute path into a lexically normalized absolute path.
/// Symlinks are deliberately not resolved: this is the path visible inside the
/// sandbox. The source of a mount is resolved separately.
pub fn normalize_absolute(path: &Path) -> PathBuf {
    debug_assert!(path.is_absolute());

    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir => out.push(Component::RootDir.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                // pop() does nothing at the root, which is the behavior wanted
                // for absolute paths such as /../../etc.
                out.pop();
            }
            Component::Normal(part) => out.push(part),
            Component::Prefix(_) => {
                // Path prefixes do not exist on Unix.
            }
        }
    }

    if out.as_os_str().is_empty() {
        PathBuf::from("/")
    } else {
        out
    }
}

pub fn path_depth(path: &Path) -> usize {
    path.components().count()
}

/// POSIX-shell-style quoting for diagnostics such as --dry-run.
pub fn shell_quote(value: &OsStr) -> Vec<u8> {
    let bytes = value.as_bytes();
    if bytes.is_empty() {
        return b"''".to_vec();
    }

    let safe = bytes
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || b"@%+=:,./-_".contains(byte));
    if safe {
        return bytes.to_vec();
    }

    let mut out = Vec::with_capacity(bytes.len() + 2);
    out.push(b'\'');
    for &byte in bytes {
        if byte == b'\'' {
            out.extend_from_slice(b"'\\''");
        } else {
            out.push(byte);
        }
    }
    out.push(b'\'');
    out
}

pub fn display_lossy(value: &OsStr) -> String {
    value.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_components_reject_path_syntax() {
        assert!(is_literal_component(OsStr::new("git")));
        assert!(is_literal_component(OsStr::new("--amend")));
        assert!(is_literal_component(OsStr::new("a.b")));
        assert!(!is_literal_component(OsStr::new("")));
        assert!(!is_literal_component(OsStr::new(".")));
        assert!(!is_literal_component(OsStr::new("..")));
        assert!(!is_literal_component(OsStr::new("a/b")));
    }

    #[test]
    fn normalization_stays_above_root() {
        assert_eq!(
            normalize_absolute(Path::new("/a/./b/../c")),
            PathBuf::from("/a/c")
        );
        assert_eq!(
            normalize_absolute(Path::new("/../../etc")),
            PathBuf::from("/etc")
        );
        assert_eq!(normalize_absolute(Path::new("/")), PathBuf::from("/"));
    }

    #[test]
    fn shell_quoting_handles_spaces_and_quotes() {
        assert_eq!(shell_quote(OsStr::new("plain")), b"plain");
        assert_eq!(shell_quote(OsStr::new("a b")), b"'a b'");
        assert_eq!(shell_quote(OsStr::new("a'b")), b"'a'\\''b'");
        assert_eq!(shell_quote(OsStr::new("")), b"''");
    }
}
