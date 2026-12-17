use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};

use crate::config::{self, EffectiveProfile};
use crate::error::{BwaError, Result};
use crate::util::{is_literal_component, with_toml_extension};

#[derive(Debug, Clone)]
pub enum SelectionKind {
    Prefix { prefix: Vec<OsString> },
    Fallback { name: OsString },
}

#[derive(Debug, Clone)]
pub struct Selection {
    pub file: PathBuf,
    pub kind: SelectionKind,
    pub variant: Option<String>,
    pub profile: EffectiveProfile,
}

pub fn select(
    config_root: &Path,
    command: &[OsString],
    fallback: Option<&OsStr>,
) -> Result<Selection> {
    if command.is_empty() {
        return Err(BwaError::usage("no program specified"));
    }

    if let Some((file, prefix_len)) = find_prefix(config_root, command)? {
        let prefix = command[..prefix_len].to_vec();
        let tail = &command[prefix_len..];
        let rule = config::load_rule(&file)?;
        let variant = config::select_variant(&rule, tail, &file)?;
        let variant_name = variant.map(|variant| variant.name.clone());
        let profile = config::effective_profile(&rule, variant);
        return Ok(Selection {
            file,
            kind: SelectionKind::Prefix { prefix },
            variant: variant_name,
            profile,
        });
    }

    let Some(name) = fallback else {
        return Err(BwaError::config(format!(
            "no rule matches program '{}' under '{}', and no --fallback was given",
            command[0].to_string_lossy(),
            config::prefixes_root(config_root).display()
        )));
    };

    let file = config::fallback_path(config_root, name)?;
    match fs::metadata(&file) {
        Ok(metadata) if metadata.is_file() => {}
        Ok(_) => {
            return Err(BwaError::config(format!(
                "fallback '{}' is not a regular file: '{}'",
                name.to_string_lossy(),
                file.display()
            )));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(BwaError::config(format!(
                "fallback '{}' does not exist at '{}'",
                name.to_string_lossy(),
                file.display()
            )));
        }
        Err(error) => {
            return Err(BwaError::config(format!(
                "cannot access fallback '{}' at '{}': {error}",
                name.to_string_lossy(),
                file.display()
            )));
        }
    }

    let rule = config::load_rule(&file)?;
    let tail = &command[1..];
    let variant = config::select_variant(&rule, tail, &file)?;
    let variant_name = variant.map(|variant| variant.name.clone());
    let profile = config::effective_profile(&rule, variant);

    Ok(Selection {
        file,
        kind: SelectionKind::Fallback {
            name: name.to_os_string(),
        },
        variant: variant_name,
        profile,
    })
}

fn find_prefix(config_root: &Path, command: &[OsString]) -> Result<Option<(PathBuf, usize)>> {
    let prefixes = config::prefixes_root(config_root);
    match fs::metadata(&prefixes) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => {
            return Err(BwaError::config(format!(
                "prefix rule path '{}' is not a directory",
                prefixes.display()
            )));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(BwaError::config(format!(
                "cannot inspect prefix rule path '{}': {error}",
                prefixes.display()
            )));
        }
    }

    let mut current = prefixes;
    let mut best: Option<(PathBuf, usize)> = None;

    for (index, token) in command.iter().enumerate() {
        if !is_literal_component(token) {
            break;
        }

        let candidate = current.join(with_toml_extension(token));
        match fs::metadata(&candidate) {
            Ok(metadata) if metadata.is_file() => {
                best = Some((candidate, index + 1));
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(BwaError::config(format!(
                    "cannot inspect prefix rule '{}': {error}",
                    candidate.display()
                )));
            }
        }

        let next = current.join(token);
        match fs::metadata(&next) {
            Ok(metadata) if metadata.is_dir() => {
                current = next;
            }
            Ok(_) => break,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => {
                return Err(BwaError::config(format!(
                    "cannot inspect prefix directory '{}': {error}",
                    next.display()
                )));
            }
        }
    }

    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn commands(parts: &[&str]) -> Vec<OsString> {
        parts.iter().map(OsString::from).collect()
    }

    fn config_tree() -> (tempfile::TempDir, PathBuf) {
        let temp = tempdir().unwrap();
        let root = temp.path().join("bwa");
        fs::create_dir_all(root.join("prefixes/git")).unwrap();
        fs::create_dir_all(root.join("fallbacks")).unwrap();
        fs::write(root.join("prefixes/git.toml"), "").unwrap();
        fs::write(
            root.join("prefixes/git/commit.toml"),
            "[variant.amend]\nincludes = [\"--amend\"]\nnetwork = true\n",
        )
        .unwrap();
        fs::write(root.join("fallbacks/default.toml"), "").unwrap();
        fs::write(
            root.join("fallbacks/variant.toml"),
            "[variant.foo]\nincludes = [\"--foo\"]\nnetwork = true\n",
        )
        .unwrap();
        (temp, root)
    }

    #[test]
    fn the_longest_literal_prefix_and_its_variant_are_selected() {
        let (_temp, root) = config_tree();

        let selection = select(&root, &commands(&["git", "commit", "--amend"]), None).unwrap();
        match &selection.kind {
            SelectionKind::Prefix { prefix } => {
                assert_eq!(prefix, &commands(&["git", "commit"]));
            }
            _ => panic!("expected a prefix"),
        }
        assert_eq!(selection.variant.as_deref(), Some("amend"));
        assert!(selection.profile.network);

        let selection = select(&root, &commands(&["git", "status"]), None).unwrap();
        match &selection.kind {
            SelectionKind::Prefix { prefix } => assert_eq!(prefix, &commands(&["git"])),
            _ => panic!("expected a prefix"),
        }
        assert_eq!(selection.variant, None);
        assert!(!selection.profile.network);
    }

    #[test]
    fn path_like_tokens_stop_matching_and_need_a_fallback() {
        let (_temp, root) = config_tree();
        assert!(select(&root, &commands(&["git/commit"]), None).is_err());
        assert!(select(&root, &commands(&["/usr/bin/git", "status"]), None).is_err());

        let selection = select(
            &root,
            &commands(&["git/commit"]),
            Some(OsStr::new("default")),
        )
        .unwrap();
        assert!(matches!(selection.kind, SelectionKind::Fallback { .. }));

        // A bad token after an already matched prefix is merely an argument.
        let selection = select(&root, &commands(&["git", "a/b"]), None).unwrap();
        match &selection.kind {
            SelectionKind::Prefix { prefix } => assert_eq!(prefix, &commands(&["git"])),
            _ => panic!("expected a prefix"),
        }
    }

    #[test]
    fn a_fallback_is_used_only_when_no_prefix_matches() {
        let (_temp, root) = config_tree();
        let selection = select(&root, &commands(&["other"]), Some(OsStr::new("default"))).unwrap();
        assert!(matches!(selection.kind, SelectionKind::Fallback { .. }));

        // The fallback need not exist when a prefix rule matches.
        let selection = select(&root, &commands(&["git"]), Some(OsStr::new("missing"))).unwrap();
        assert!(matches!(selection.kind, SelectionKind::Prefix { .. }));

        let error = select(&root, &commands(&["other"]), Some(OsStr::new("missing")))
            .unwrap_err()
            .to_string();
        assert!(error.contains("does not exist"), "{error}");
    }

    #[test]
    fn fallback_variants_look_only_after_the_program_token() {
        let (_temp, root) = config_tree();
        let selection = select(
            &root,
            &commands(&["other", "--foo"]),
            Some(OsStr::new("variant")),
        )
        .unwrap();
        assert_eq!(selection.variant.as_deref(), Some("foo"));
        assert!(selection.profile.network);

        let selection = select(
            &root,
            &commands(&["other", "value"]),
            Some(OsStr::new("variant")),
        )
        .unwrap();
        assert_eq!(selection.variant, None);
        assert!(!selection.profile.network);
    }

    #[test]
    fn invalid_fallback_names_are_rejected_even_before_use() {
        let (_temp, root) = config_tree();
        let error = select(&root, &commands(&["other"]), Some(OsStr::new("../escape")))
            .unwrap_err()
            .to_string();
        assert!(error.contains("invalid fallback name"), "{error}");
    }
}
