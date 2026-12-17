use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::path::Path;

use globset::{Glob, GlobMatcher};

use crate::config::EnvSpec;
use crate::error::{BwaError, Result};

pub const DEFAULT_ENV_NAMES: &[&str] = &[
    "PATH",
    "HOME",
    "USER",
    "LOGNAME",
    "SHELL",
    "TERM",
    "COLORTERM",
    "LANG",
    "TZ",
    "EDITOR",
    "VISUAL",
    "PAGER",
];

pub const DEFAULT_LOCALE_PATTERN: &str = "LC_*";
const DEFAULT_TMPDIR: &str = "/tmp";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvOrigin {
    Default,
    DefaultPattern(String),
    Inherited,
    InheritedPattern(String),
    Set,
    Fixed,
    WorkingDirectory,
}

impl fmt::Display for EnvOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => f.write_str("default"),
            Self::DefaultPattern(pattern) => write!(f, "default pattern {pattern}"),
            Self::Inherited => f.write_str("inherited"),
            Self::InheritedPattern(pattern) => write!(f, "pattern {pattern}"),
            Self::Set => f.write_str("set by rule"),
            Self::Fixed => f.write_str("fixed"),
            Self::WorkingDirectory => f.write_str("working directory"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct EnvPlan {
    pub vars: BTreeMap<OsString, OsString>,
    pub origins: BTreeMap<OsString, EnvOrigin>,
}

pub fn plan(
    host: &BTreeMap<OsString, OsString>,
    spec: &EnvSpec,
    workdir: &Path,
) -> Result<EnvPlan> {
    let mut vars = BTreeMap::new();
    let mut origins = BTreeMap::new();

    for name in DEFAULT_ENV_NAMES {
        let key = OsStr::new(name);
        if let Some(value) = host.get(key) {
            vars.insert(OsString::from(name), value.clone());
            origins.insert(OsString::from(name), EnvOrigin::Default);
        }
    }

    let locale = Glob::new(DEFAULT_LOCALE_PATTERN)
        .map_err(|error| BwaError::config(format!("invalid built-in locale pattern: {error}")))?
        .compile_matcher();
    for (name, value) in host {
        let Some(name_text) = name.to_str() else {
            continue;
        };
        if locale.is_match(name_text) {
            vars.insert(name.clone(), value.clone());
            origins.insert(
                name.clone(),
                EnvOrigin::DefaultPattern(DEFAULT_LOCALE_PATTERN.to_string()),
            );
        }
    }

    vars.insert(OsString::from("TMPDIR"), OsString::from(DEFAULT_TMPDIR));
    origins.insert(OsString::from("TMPDIR"), EnvOrigin::Fixed);

    for name in spec.inherit.iter().flatten() {
        let key = OsStr::new(name);
        if let Some(value) = host.get(key) {
            vars.insert(OsString::from(name), value.clone());
            origins.insert(OsString::from(name), EnvOrigin::Inherited);
        }
    }

    let patterns = compile_patterns(spec.inherit_patterns.as_deref().unwrap_or(&[]))?;
    for (name, value) in host {
        let Some(name_text) = name.to_str() else {
            continue;
        };
        for (pattern, matcher) in &patterns {
            if matcher.is_match(name_text) {
                vars.insert(name.clone(), value.clone());
                origins.insert(name.clone(), EnvOrigin::InheritedPattern(pattern.clone()));
                break;
            }
        }
    }

    for (name, value) in spec.set.iter().flatten() {
        vars.insert(OsString::from(name), OsString::from(value));
        origins.insert(OsString::from(name), EnvOrigin::Set);
    }

    for name in spec.unset.iter().flatten() {
        vars.remove(OsStr::new(name));
        origins.remove(OsStr::new(name));
    }

    // bwrap always sets PWD to the directory it changed into, after applying
    // --setenv/--unsetenv. Reflect that final value here instead of pretending
    // a rule can unset or redirect it.
    vars.insert(OsString::from("PWD"), workdir.as_os_str().to_os_string());
    origins.insert(OsString::from("PWD"), EnvOrigin::WorkingDirectory);

    Ok(EnvPlan { vars, origins })
}

fn compile_patterns(patterns: &[String]) -> Result<Vec<(String, GlobMatcher)>> {
    patterns
        .iter()
        .map(|pattern| {
            let glob = Glob::new(pattern).map_err(|error| {
                BwaError::config(format!("invalid environment pattern '{pattern}': {error}"))
            })?;
            Ok((pattern.clone(), glob.compile_matcher()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host_env() -> BTreeMap<OsString, OsString> {
        [
            ("PATH", "/usr/bin"),
            ("HOME", "/home/tester"),
            ("TERM", "xterm-256color"),
            ("LANG", "en_US.UTF-8"),
            ("LC_MESSAGES", "C"),
            ("SECRET_TOKEN", "do-not-leak"),
            ("TMPDIR", "/host/tmp"),
            ("EDITOR", "vim"),
            ("VISUAL", "nvim"),
            ("PAGER", "less -FRX"),
        ]
        .into_iter()
        .map(|(name, value)| (OsString::from(name), OsString::from(value)))
        .collect()
    }

    #[test]
    fn defaults_are_limited_and_tmpdir_is_private() {
        let plan = plan(&host_env(), &EnvSpec::default(), Path::new("/work")).unwrap();
        assert_eq!(plan.vars.get(OsStr::new("PATH")).unwrap(), "/usr/bin");
        assert_eq!(plan.vars.get(OsStr::new("LANG")).unwrap(), "en_US.UTF-8");
        assert_eq!(plan.vars.get(OsStr::new("LC_MESSAGES")).unwrap(), "C");
        assert_eq!(plan.vars.get(OsStr::new("TMPDIR")).unwrap(), "/tmp");
        assert_eq!(plan.vars.get(OsStr::new("PWD")).unwrap(), "/work");
        assert!(!plan.vars.contains_key(OsStr::new("SECRET_TOKEN")));
        assert_eq!(
            plan.origins.get(OsStr::new("TMPDIR")),
            Some(&EnvOrigin::Fixed)
        );
    }

    #[test]
    fn inherit_set_and_unset_have_the_documented_precedence() {
        let spec = EnvSpec {
            inherit: Some(vec![
                "SECRET_TOKEN".into(),
                "MISSING".into(),
                "TMPDIR".into(),
            ]),
            inherit_patterns: Some(vec!["LC_*".into()]),
            set: Some(
                [("SECRET_TOKEN", "overridden"), ("ADDED", "yes")]
                    .into_iter()
                    .map(|(name, value)| (name.to_string(), value.to_string()))
                    .collect(),
            ),
            unset: Some(vec!["LANG".into(), "TMPDIR".into()]),
        };

        let plan = plan(&host_env(), &spec, Path::new("/work")).unwrap();
        assert_eq!(
            plan.vars.get(OsStr::new("SECRET_TOKEN")).unwrap(),
            "overridden"
        );
        assert_eq!(plan.vars.get(OsStr::new("ADDED")).unwrap(), "yes");
        assert!(!plan.vars.contains_key(OsStr::new("MISSING")));
        assert!(!plan.vars.contains_key(OsStr::new("LANG")));
        assert!(!plan.vars.contains_key(OsStr::new("TMPDIR")));
        assert_eq!(
            plan.origins.get(OsStr::new("SECRET_TOKEN")),
            Some(&EnvOrigin::Set)
        );
    }

    #[test]
    fn generic_cli_preferences_are_copied_from_the_host() {
        let plan = plan(&host_env(), &EnvSpec::default(), Path::new("/work")).unwrap();
        assert_eq!(plan.vars.get(OsStr::new("EDITOR")).unwrap(), "vim");
        assert_eq!(plan.vars.get(OsStr::new("VISUAL")).unwrap(), "nvim");
        assert_eq!(plan.vars.get(OsStr::new("PAGER")).unwrap(), "less -FRX");
        assert_eq!(
            plan.origins.get(OsStr::new("EDITOR")),
            Some(&EnvOrigin::Default)
        );
    }

    #[test]
    fn a_star_pattern_can_expose_everything() {
        let spec = EnvSpec {
            inherit_patterns: Some(vec!["*".into()]),
            ..EnvSpec::default()
        };
        let plan = plan(&host_env(), &spec, Path::new("/work")).unwrap();
        assert_eq!(
            plan.vars.get(OsStr::new("SECRET_TOKEN")).unwrap(),
            "do-not-leak"
        );
        assert_eq!(plan.vars.get(OsStr::new("TMPDIR")).unwrap(), "/host/tmp");
        assert_eq!(plan.vars.get(OsStr::new("PWD")).unwrap(), "/work");
    }
}
