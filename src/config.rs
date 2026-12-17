use std::collections::{BTreeMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use globset::Glob;
use serde::Deserialize;
use xdg::BaseDirectories;

use crate::error::{BwaError, Result};
use crate::util::{is_literal_component, with_toml_extension};

pub const DEFAULT_READABLE: &str = ".";

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnvSpec {
    #[serde(default)]
    pub inherit: Option<Vec<String>>,
    #[serde(default)]
    pub inherit_patterns: Option<Vec<String>>,
    #[serde(default)]
    pub set: Option<BTreeMap<String, String>>,
    #[serde(default)]
    pub unset: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct ProfileSpec {
    pub readable: Option<Vec<String>>,
    pub writable: Option<Vec<String>>,
    pub network: Option<bool>,
    pub env: Option<EnvSpec>,
}

#[derive(Debug, Clone)]
pub struct Variant {
    pub name: String,
    pub includes: Vec<String>,
    pub profile: ProfileSpec,
}

#[derive(Debug, Clone)]
pub struct RuleDef {
    pub base: ProfileSpec,
    pub variants: Vec<Variant>,
}

#[derive(Debug, Clone)]
pub struct EffectiveProfile {
    pub readable: Vec<String>,
    pub writable: Vec<String>,
    pub network: bool,
    pub env: EnvSpec,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRule {
    #[serde(default)]
    readable: Option<Vec<String>>,
    #[serde(default)]
    writable: Option<Vec<String>>,
    #[serde(default)]
    network: Option<bool>,
    #[serde(default)]
    env: Option<EnvSpec>,
    #[serde(default)]
    variant: Option<BTreeMap<String, RawVariant>>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawVariant {
    includes: Vec<String>,
    #[serde(default)]
    readable: Option<Vec<String>>,
    #[serde(default)]
    writable: Option<Vec<String>>,
    #[serde(default)]
    network: Option<bool>,
    #[serde(default)]
    env: Option<EnvSpec>,
}

impl RawRule {
    fn into_rule(self) -> RuleDef {
        let base = ProfileSpec {
            readable: self.readable,
            writable: self.writable,
            network: self.network,
            env: self.env,
        };

        let variants = self
            .variant
            .unwrap_or_default()
            .into_iter()
            .map(|(name, raw)| Variant {
                name,
                includes: raw.includes,
                profile: ProfileSpec {
                    readable: raw.readable,
                    writable: raw.writable,
                    network: raw.network,
                    env: raw.env,
                },
            })
            .collect();

        RuleDef { base, variants }
    }
}

const DEFAULT_FALLBACK_TOML: &str = include_str!("../examples/config/fallbacks/default.toml");

pub fn config_root() -> Result<PathBuf> {
    BaseDirectories::with_prefix("bwa")
        .get_config_home()
        .ok_or_else(|| {
            BwaError::config(
                "cannot locate the XDG configuration directory: no home directory is available",
            )
        })
}

#[derive(Debug)]
pub struct InitResult {
    pub config_root: PathBuf,
    pub prefixes_root: PathBuf,
    pub fallback_path: PathBuf,
    pub fallback_written: bool,
}

/// Create the configuration layout from the checked-in example fallback.
/// Refuse to write anything unless the XDG configuration directory is known
/// from an absolute XDG_CONFIG_HOME or HOME.
pub fn init() -> Result<InitResult> {
    let xdg_known = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .is_some_and(|path| path.is_absolute());
    let home_known = std::env::var_os("HOME")
        .map(PathBuf::from)
        .is_some_and(|path| path.is_absolute());
    if !xdg_known && !home_known {
        return Err(BwaError::config(
            "cannot locate the XDG configuration directory: neither XDG_CONFIG_HOME nor HOME is set to an absolute path",
        ));
    }

    let config_root = config_root()?;
    if !config_root.is_absolute() {
        return Err(BwaError::config(format!(
            "cannot initialize unknown configuration directory '{}': expected an absolute path",
            config_root.display()
        )));
    }

    let prefixes = prefixes_root(&config_root);
    let fallbacks = fallbacks_root(&config_root);
    let fallback = fallback_path(&config_root, OsStr::new("default"))?;

    fs::create_dir_all(&prefixes).map_err(|error| {
        BwaError::config(format!(
            "cannot create configuration directory '{}': {error}",
            prefixes.display()
        ))
    })?;
    fs::create_dir_all(&fallbacks).map_err(|error| {
        BwaError::config(format!(
            "cannot create configuration directory '{}': {error}",
            fallbacks.display()
        ))
    })?;

    let fallback_written = match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&fallback)
    {
        Ok(mut file) => {
            file.write_all(DEFAULT_FALLBACK_TOML.as_bytes())
                .and_then(|()| file.flush())
                .map_err(|error| {
                    BwaError::config(format!(
                        "cannot write fallback file '{}': {error}",
                        fallback.display()
                    ))
                })?;
            true
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => false,
        Err(error) => {
            return Err(BwaError::config(format!(
                "cannot create fallback file '{}': {error}",
                fallback.display()
            )));
        }
    };

    Ok(InitResult {
        config_root,
        prefixes_root: prefixes,
        fallback_path: fallback,
        fallback_written,
    })
}

pub fn prefixes_root(config_root: &Path) -> PathBuf {
    config_root.join("prefixes")
}

pub fn fallbacks_root(config_root: &Path) -> PathBuf {
    config_root.join("fallbacks")
}

pub fn fallback_path(config_root: &Path, name: &OsStr) -> Result<PathBuf> {
    if !is_literal_component(name) {
        return Err(BwaError::config(format!(
            "invalid fallback name '{}': it must be one path component, not '.' or '..'",
            name.to_string_lossy()
        )));
    }
    Ok(fallbacks_root(config_root).join(with_toml_extension(name)))
}

pub fn load_rule(path: &Path) -> Result<RuleDef> {
    let text = fs::read_to_string(path).map_err(|error| {
        BwaError::config(format!(
            "cannot read rule file '{}': {error}",
            path.display()
        ))
    })?;
    let raw: RawRule = toml::from_str(&text).map_err(|error| {
        BwaError::config(format!("invalid rule file '{}': {error}", path.display()))
    })?;

    let rule = raw.into_rule();
    validate_rule(&rule, path)?;
    Ok(rule)
}

fn validate_rule(rule: &RuleDef, path: &Path) -> Result<()> {
    validate_profile(&rule.base, path, "base")?;

    for variant in &rule.variants {
        if variant.includes.is_empty() {
            return Err(rule_error(
                path,
                format!(
                    "variant '{}' must have a nonempty includes list",
                    variant.name
                ),
            ));
        }

        let mut seen = HashSet::new();
        for include in &variant.includes {
            if include.contains('\0') {
                return Err(rule_error(
                    path,
                    format!(
                        "variant '{}': includes entries cannot contain NUL",
                        variant.name
                    ),
                ));
            }
            if !seen.insert(include.as_str()) {
                return Err(rule_error(
                    path,
                    format!(
                        "variant '{}': duplicate includes entry '{}'",
                        variant.name, include
                    ),
                ));
            }
        }

        validate_profile(
            &variant.profile,
            path,
            &format!("variant '{}'", variant.name),
        )?;
    }

    Ok(())
}

fn validate_profile(profile: &ProfileSpec, path: &Path, context: &str) -> Result<()> {
    for (field, values) in [
        ("readable", profile.readable.as_deref()),
        ("writable", profile.writable.as_deref()),
    ] {
        let Some(values) = values else {
            continue;
        };
        for value in values {
            if value.is_empty() {
                return Err(rule_error(
                    path,
                    format!("{context}: {field} entries cannot be empty"),
                ));
            }
            if value.contains('\0') {
                return Err(rule_error(
                    path,
                    format!("{context}: {field} entries cannot contain NUL"),
                ));
            }
            if value.starts_with('~') && value != "~" && !value.starts_with("~/") {
                return Err(rule_error(
                    path,
                    format!(
                        "{context}: unsupported home expansion in {field} entry '{value}'; use '~' or '~/'"
                    ),
                ));
            }
        }
    }

    if let Some(env) = &profile.env {
        validate_env_spec(env, path, &format!("{context} env"))?;
    }

    Ok(())
}

fn validate_env_spec(env: &EnvSpec, path: &Path, context: &str) -> Result<()> {
    for name in env.inherit.iter().flatten() {
        validate_env_name(name)
            .map_err(|message| rule_error(path, format!("{context}.inherit: {message}")))?;
    }
    for pattern in env.inherit_patterns.iter().flatten() {
        if pattern.contains('\0') {
            return Err(rule_error(
                path,
                format!("{context}.inherit_patterns: pattern cannot contain NUL"),
            ));
        }
        Glob::new(pattern).map_err(|error| {
            rule_error(
                path,
                format!("{context}.inherit_patterns: invalid glob '{pattern}': {error}"),
            )
        })?;
    }
    if let Some(set) = &env.set {
        for (name, value) in set {
            validate_env_name(name)
                .map_err(|message| rule_error(path, format!("{context}.set: {message}")))?;
            if value.contains('\0') {
                return Err(rule_error(
                    path,
                    format!("{context}.set: value for '{name}' cannot contain NUL"),
                ));
            }
        }
    }
    for name in env.unset.iter().flatten() {
        validate_env_name(name)
            .map_err(|message| rule_error(path, format!("{context}.unset: {message}")))?;
    }
    Ok(())
}

fn validate_env_name(name: &str) -> std::result::Result<(), String> {
    if name.is_empty() {
        return Err("environment variable names cannot be empty".into());
    }
    if name.contains('=') {
        return Err(format!(
            "environment variable name '{name}' cannot contain '='"
        ));
    }
    if name.contains('\0') {
        return Err(format!(
            "environment variable name '{name}' cannot contain NUL"
        ));
    }
    Ok(())
}

fn rule_error(path: &Path, message: impl Into<String>) -> BwaError {
    BwaError::config(format!(
        "invalid rule file '{}': {}",
        path.display(),
        message.into()
    ))
}

pub fn effective_profile(rule: &RuleDef, variant: Option<&Variant>) -> EffectiveProfile {
    let spec = match variant {
        Some(variant) => merge_profile(&rule.base, &variant.profile),
        None => rule.base.clone(),
    };
    spec.into_effective()
}

impl ProfileSpec {
    fn into_effective(self) -> EffectiveProfile {
        EffectiveProfile {
            readable: self
                .readable
                .unwrap_or_else(|| vec![DEFAULT_READABLE.to_string()]),
            writable: self.writable.unwrap_or_default(),
            network: self.network.unwrap_or(false),
            env: self.env.unwrap_or_default(),
        }
    }
}

fn merge_profile(base: &ProfileSpec, overlay: &ProfileSpec) -> ProfileSpec {
    ProfileSpec {
        readable: overlay.readable.clone().or_else(|| base.readable.clone()),
        writable: overlay.writable.clone().or_else(|| base.writable.clone()),
        network: overlay.network.or(base.network),
        env: merge_env(base.env.as_ref(), overlay.env.as_ref()),
    }
}

fn merge_env(base: Option<&EnvSpec>, overlay: Option<&EnvSpec>) -> Option<EnvSpec> {
    let (Some(base), Some(overlay)) = (base, overlay) else {
        return overlay.or(base).cloned();
    };

    let set = match (&base.set, &overlay.set) {
        (None, None) => None,
        (Some(base), None) => Some(base.clone()),
        (None, Some(overlay)) => Some(overlay.clone()),
        (Some(base), Some(overlay)) => {
            let mut merged = base.clone();
            for (name, value) in overlay {
                merged.insert(name.clone(), value.clone());
            }
            Some(merged)
        }
    };

    Some(EnvSpec {
        inherit: overlay.inherit.clone().or_else(|| base.inherit.clone()),
        inherit_patterns: overlay
            .inherit_patterns
            .clone()
            .or_else(|| base.inherit_patterns.clone()),
        set,
        unset: overlay.unset.clone().or_else(|| base.unset.clone()),
    })
}

/// Choose the most specific variant whose includes all occur in `tail`.
/// Lower-specificity matches are ignored; an equal highest count is ambiguous.
pub fn select_variant<'a>(
    rule: &'a RuleDef,
    tail: &[OsString],
    path: &Path,
) -> Result<Option<&'a Variant>> {
    let present: HashSet<&str> = tail.iter().filter_map(|arg| arg.to_str()).collect();

    let mut best: Vec<&Variant> = Vec::new();
    for variant in &rule.variants {
        if variant
            .includes
            .iter()
            .all(|include| present.contains(include.as_str()))
        {
            match best.first() {
                Some(first) if variant.includes.len() < first.includes.len() => {}
                Some(first) if variant.includes.len() > first.includes.len() => {
                    best.clear();
                    best.push(variant);
                }
                Some(_) => best.push(variant),
                None => best.push(variant),
            }
        }
    }

    match best.as_slice() {
        [] => Ok(None),
        [only] => Ok(Some(*only)),
        many => {
            let names = many
                .iter()
                .map(|variant| format!("'{}'", variant.name))
                .collect::<Vec<_>>()
                .join(", ");
            Err(BwaError::config(format!(
                "rule file '{}': variants {names} match with the same specificity; add a more specific variant for this combination",
                path.display()
            )))
        }
    }
}

#[derive(Debug)]
pub struct CheckSummary {
    pub files: usize,
    pub errors: Vec<String>,
}

pub fn validate_config_tree(config_root: &Path) -> Result<CheckSummary> {
    let metadata = fs::metadata(config_root).map_err(|error| {
        BwaError::config(format!(
            "configuration directory '{}' is not accessible: {error}",
            config_root.display()
        ))
    })?;
    if !metadata.is_dir() {
        return Err(BwaError::config(format!(
            "configuration path '{}' is not a directory",
            config_root.display()
        )));
    }

    let mut files = Vec::new();
    let mut errors = Vec::new();

    let prefixes = prefixes_root(config_root);
    let mut seen_dirs = HashSet::new();
    collect_toml_recursive(&prefixes, &mut files, &mut errors, &mut seen_dirs);

    let fallbacks = fallbacks_root(config_root);
    collect_toml_direct(&fallbacks, &mut files, &mut errors);

    files.sort();
    files.dedup();

    for file in &files {
        if let Err(error) = load_rule(file) {
            errors.push(error.to_string());
        }
    }

    Ok(CheckSummary {
        files: files.len(),
        errors,
    })
}

fn is_toml_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension == "toml")
}

fn collect_toml_recursive(
    dir: &Path,
    files: &mut Vec<PathBuf>,
    errors: &mut Vec<String>,
    seen_dirs: &mut HashSet<PathBuf>,
) {
    match fs::metadata(dir) {
        Ok(metadata) => {
            if !metadata.is_dir() {
                errors.push(format!("'{}' is not a directory", dir.display()));
                return;
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            errors.push(format!(
                "cannot inspect directory '{}': {error}",
                dir.display()
            ));
            return;
        }
    }

    match fs::canonicalize(dir) {
        Ok(canonical) => {
            if !seen_dirs.insert(canonical) {
                return;
            }
        }
        Err(error) => {
            errors.push(format!(
                "cannot resolve directory '{}': {error}",
                dir.display()
            ));
            return;
        }
    }

    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            errors.push(format!(
                "cannot read directory '{}': {error}",
                dir.display()
            ));
            return;
        }
    };

    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                errors.push(format!(
                    "cannot read an entry in '{}': {error}",
                    dir.display()
                ));
                continue;
            }
        };
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(error) => {
                errors.push(format!("cannot inspect '{}': {error}", path.display()));
                continue;
            }
        };

        if file_type.is_dir() {
            collect_toml_recursive(&path, files, errors, seen_dirs);
        } else if file_type.is_file() {
            if is_toml_file(&path) {
                files.push(path);
            }
        } else if file_type.is_symlink() {
            match fs::metadata(&path) {
                Ok(metadata) if metadata.is_dir() => {
                    collect_toml_recursive(&path, files, errors, seen_dirs);
                }
                Ok(metadata) if metadata.is_file() => {
                    if is_toml_file(&path) {
                        files.push(path);
                    }
                }
                Ok(_) => {}
                Err(error) => errors.push(format!(
                    "cannot inspect symlink '{}': {error}",
                    path.display()
                )),
            }
        }
    }
}

fn collect_toml_direct(dir: &Path, files: &mut Vec<PathBuf>, errors: &mut Vec<String>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            errors.push(format!(
                "cannot read directory '{}': {error}",
                dir.display()
            ));
            return;
        }
    };

    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                errors.push(format!(
                    "cannot read an entry in '{}': {error}",
                    dir.display()
                ));
                continue;
            }
        };
        let path = entry.path();
        match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => {
                if is_toml_file(&path) {
                    files.push(path);
                }
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => errors.push(format!("cannot inspect '{}': {error}", path.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    fn write_rule(text: &str) -> (tempfile::TempDir, PathBuf) {
        let temp = tempdir().unwrap();
        let path = temp.path().join("rule.toml");
        fs::write(&path, text).unwrap();
        (temp, path)
    }

    #[test]
    fn unknown_fields_are_rejected() {
        let (_temp, path) = write_rule("writable = [\".\"]\ntypo = true\n");
        let error = load_rule(&path).unwrap_err().to_string();
        assert!(error.contains("unknown field"), "{error}");
    }

    #[test]
    fn defaults_apply_only_to_fields_that_were_not_set() {
        let (_temp, path) = write_rule(
            r#"
readable = [".", "~/.ssh"]
writable = ["."]

[variant.empty]
includes = ["--empty"]
readable = []

[variant.net]
includes = ["--net"]
network = true
"#,
        );
        let rule = load_rule(&path).unwrap();

        let base = effective_profile(&rule, None);
        assert_eq!(base.readable, vec![".", "~/.ssh"]);
        assert_eq!(base.writable, vec!["."]);
        assert!(!base.network);

        let empty = select_variant(&rule, &[OsString::from("--empty")], &path)
            .unwrap()
            .unwrap();
        let profile = effective_profile(&rule, Some(empty));
        assert!(profile.readable.is_empty());
        assert_eq!(profile.writable, vec!["."]);
        assert!(!profile.network);

        let net = select_variant(&rule, &[OsString::from("--net")], &path)
            .unwrap()
            .unwrap();
        let profile = effective_profile(&rule, Some(net));
        assert_eq!(profile.readable, vec![".", "~/.ssh"]);
        assert!(profile.network);

        let (_empty_temp, empty_path) = write_rule("");
        let rule = load_rule(&empty_path).unwrap();
        let profile = effective_profile(&rule, None);
        assert_eq!(profile.readable, vec!["."]);
        assert!(profile.writable.is_empty());
    }

    #[test]
    fn env_tables_merge_by_key_when_a_variant_overrides_them() {
        let (_temp, path) = write_rule(
            r#"
[env]
inherit = ["A"]
set = { FOO = "base", BAR = "base" }

[variant.x]
includes = ["--x"]

[variant.x.env]
inherit = ["B"]

[variant.x.env.set]
FOO = "variant"
"#,
        );
        let rule = load_rule(&path).unwrap();
        let chosen = select_variant(&rule, &[OsString::from("--x")], &path)
            .unwrap()
            .unwrap();
        let profile = effective_profile(&rule, Some(chosen));
        assert_eq!(profile.env.inherit.unwrap(), vec!["B"]);
        let set = profile.env.set.unwrap();
        assert_eq!(set.get("FOO").unwrap(), "variant");
        assert_eq!(set.get("BAR").unwrap(), "base");
    }

    #[test]
    fn every_include_is_required_and_specificity_is_count_based() {
        let (_temp, path) = write_rule(
            r#"
[variant.a]
includes = ["-a"]

[variant.b]
includes = ["-b"]

[variant.ab]
includes = ["-a", "-b"]
"#,
        );
        let rule = load_rule(&path).unwrap();

        let a = select_variant(
            &rule,
            &[OsString::from("-a"), OsString::from("value")],
            &path,
        )
        .unwrap()
        .unwrap();
        assert_eq!(a.name, "a");

        let none = select_variant(&rule, &[OsString::from("-a"), OsString::from("-b")], &path)
            .unwrap()
            .unwrap();
        assert_eq!(none.name, "ab");
    }

    #[test]
    fn equal_specificity_matches_are_ambiguous() {
        let (_temp, path) = write_rule(
            r#"
[variant.a]
includes = ["-a"]

[variant.b]
includes = ["-b"]
"#,
        );
        let rule = load_rule(&path).unwrap();
        let error = select_variant(&rule, &[OsString::from("-a"), OsString::from("-b")], &path)
            .unwrap_err()
            .to_string();
        assert!(error.contains("same specificity"), "{error}");
        assert!(error.contains("'a'"), "{error}");
        assert!(error.contains("'b'"), "{error}");
    }

    #[test]
    fn invalid_variant_includes_are_rejected() {
        let (_temp, path) = write_rule(
            r#"
[variant.a]
includes = ["--one", "--one"]
"#,
        );
        let error = load_rule(&path).unwrap_err().to_string();
        assert!(error.contains("duplicate includes"), "{error}");

        let (_temp, path) = write_rule(
            r#"
[variant.a]
includes = []
"#,
        );
        let error = load_rule(&path).unwrap_err().to_string();
        assert!(error.contains("nonempty includes"), "{error}");
    }

    #[test]
    fn environment_patterns_names_and_values_are_validated() {
        let (_temp, path) = write_rule(
            r#"
[env]
inherit = ["BAD=NAME"]
"#,
        );
        let error = load_rule(&path).unwrap_err().to_string();
        assert!(error.contains("cannot contain '='"), "{error}");

        let (_temp, path) = write_rule(
            r#"
[env]
inherit_patterns = ["["]
"#,
        );
        let error = load_rule(&path).unwrap_err().to_string();
        assert!(error.contains("invalid glob"), "{error}");
    }

    #[test]
    fn checking_the_tree_validates_prefixes_and_top_level_fallbacks() {
        let temp = tempdir().unwrap();
        let root = temp.path().join("bwa");
        fs::create_dir_all(root.join("prefixes/git")).unwrap();
        fs::create_dir_all(root.join("fallbacks")).unwrap();
        fs::write(root.join("prefixes/git.toml"), "").unwrap();
        fs::write(root.join("prefixes/git/commit.toml"), "not = [valid").unwrap();
        fs::write(root.join("fallbacks/default.toml"), "").unwrap();
        fs::write(root.join("fallbacks/ignored.txt"), "ignored").unwrap();

        let summary = validate_config_tree(&root).unwrap();
        assert_eq!(summary.files, 3);
        assert_eq!(summary.errors.len(), 1);
        assert!(summary.errors[0].contains("commit.toml"));

        fs::write(root.join("fallbacks/default.toml"), "bad = true\n").unwrap();
        let summary = validate_config_tree(&root).unwrap();
        assert_eq!(summary.errors.len(), 2);
    }

    #[test]
    fn literal_prefix_components_cannot_escape_the_fallback_directory() {
        assert!(fallback_path(Path::new("/config"), OsStr::new("../escape")).is_err());
        assert_eq!(
            fallback_path(Path::new("/config"), OsStr::new("default")).unwrap(),
            PathBuf::from("/config/fallbacks/default.toml")
        );
    }
}
