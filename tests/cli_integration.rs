use std::collections::HashMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::tempdir;

struct Fixture {
    _temp: tempfile::TempDir,
    xdg: PathBuf,
    config_root: PathBuf,
    home: PathBuf,
    project: PathBuf,
    bin: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempdir().unwrap();
        let xdg = temp.path().join("xdg");
        let config_root = xdg.join("bwa");
        let home = temp.path().join("home");
        let project = temp.path().join("project");
        let bin = temp.path().join("bin");
        fs::create_dir_all(config_root.join("prefixes")).unwrap();
        fs::create_dir_all(config_root.join("fallbacks")).unwrap();
        fs::create_dir_all(home.join("readable-dir")).unwrap();
        fs::create_dir_all(project.join("writable-dir")).unwrap();
        fs::create_dir_all(&bin).unwrap();

        let fixture = Self {
            _temp: temp,
            xdg,
            config_root,
            home,
            project,
            bin,
        };
        fixture.install_bwrap(0);
        fixture.install_fake_program();
        fixture
    }

    fn install_bwrap(&self, exit_status: i32) {
        write_executable(
            &self.bin.join("bwrap"),
            &format!(
                "#!/bin/sh\n\
                 if [ \"${{BWA_TEST_SECRET+set}}\" = set ]; then\n\
                   printf 'HELPER_SECRET=present\\n'\n\
                 else\n\
                   printf 'HELPER_SECRET=absent\\n'\n\
                 fi\n\
                 for arg in \"$@\"; do printf 'ARG=%s\\n' \"$arg\"; done\n\
                 exit {exit_status}\n"
            ),
        );
    }

    fn install_fake_program(&self) {
        write_executable(
            &self.bin.join("fakecmd"),
            "#!/bin/sh\nprintf 'FAKE_PROGRAM_RAN\\n'\n",
        );
    }

    fn write_rule(&self, rel: &str, contents: &str) -> PathBuf {
        let path = self.config_root.join("prefixes").join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, contents).unwrap();
        path
    }

    fn write_fallback(&self, name: &str, contents: &str) -> PathBuf {
        let path = self
            .config_root
            .join("fallbacks")
            .join(format!("{name}.toml"));
        fs::write(&path, contents).unwrap();
        path
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_bwa"));
        command.current_dir(&self.project);
        command.env_clear();
        command.env("PATH", &self.bin);
        command.env("HOME", &self.home);
        command.env("XDG_CONFIG_HOME", &self.xdg);
        command.env("BWA_TEST_SECRET", "host-secret-value");
        command.env("INHERITED_VAR", "inherited-secret-value");
        command.env("PATTERN_ONE", "pattern-secret-value");
        command.env("UNSET_VAR", "should-not-appear");
        command.args(args);
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }

    fn canonical_project(&self) -> PathBuf {
        fs::canonicalize(&self.project).unwrap()
    }

    fn canonical_program(&self) -> PathBuf {
        fs::canonicalize(self.bin.join("fakecmd")).unwrap()
    }
}

fn write_executable(path: &Path, contents: &str) {
    fs::write(path, contents).unwrap();
    let mut permissions = fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions).unwrap();
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

struct Captured {
    args: Vec<String>,
    helper_secret_present: bool,
}

fn capture(output: &Output) -> Captured {
    let stdout = String::from_utf8(output.stdout.clone()).unwrap();
    let mut lines = stdout.lines();
    let helper_line = lines
        .next()
        .expect("fake bwrap did not print its helper environment marker");
    let helper_secret_present = match helper_line {
        "HELPER_SECRET=absent" => false,
        "HELPER_SECRET=present" => true,
        other => panic!("unexpected helper marker: {other}"),
    };
    let args = lines
        .map(|line| {
            line.strip_prefix("ARG=")
                .unwrap_or_else(|| panic!("unexpected fake bwrap line: {line}"))
                .to_string()
        })
        .collect();
    Captured {
        args,
        helper_secret_present,
    }
}

fn setenv_map(args: &[String]) -> HashMap<String, String> {
    let mut env = HashMap::new();
    let mut index = 0;
    while index < args.len() {
        if args[index] == "--setenv" {
            env.insert(args[index + 1].clone(), args[index + 2].clone());
            index += 3;
        } else {
            index += 1;
        }
    }
    env
}

fn has_ro_bind(args: &[String], source: &Path, dest: &Path) -> bool {
    args.windows(3).any(|window| {
        window[0] == "--ro-bind" && Path::new(&window[1]) == source && Path::new(&window[2]) == dest
    })
}

fn has_bind(args: &[String], source: &Path, dest: &Path) -> bool {
    args.windows(3).any(|window| {
        window[0] == "--bind" && Path::new(&window[1]) == source && Path::new(&window[2]) == dest
    })
}

fn chdir_value(args: &[String]) -> Option<&str> {
    args.windows(2)
        .find(|window| window[0] == "--chdir")
        .map(|window| window[1].as_str())
}

fn full_rule() -> &'static str {
    r#"
readable = [".", "~/readable-dir"]
writable = ["writable-dir"]
network = false

[env]
inherit = ["INHERITED_VAR"]
inherit_patterns = ["PATTERN_*"]
set = { SET_VAR = "set-value" }
unset = ["UNSET_VAR"]

[variant.nowrite]
includes = ["--no-write"]
writable = []
"#
}

#[test]
fn run_builds_the_sandbox_environment_and_exposes_only_expected_paths() {
    let fixture = Fixture::new();
    fixture.write_rule("fakecmd.toml", full_rule());

    let output = fixture.run(&["fakecmd", "arg1", "--flag"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let captured = capture(&output);
    assert!(!captured.helper_secret_present);
    let args = captured.args;

    assert!(args.contains(&"--unshare-user".into()));
    assert!(args.contains(&"--unshare-pid".into()));
    assert!(args.contains(&"--unshare-ipc".into()));
    assert!(args.contains(&"--unshare-uts".into()));
    assert!(args.contains(&"--unshare-net".into()));
    assert!(args.contains(&"--clearenv".into()));
    assert!(!args.contains(&"--new-session".into()));
    assert!(!args.iter().any(|arg| arg == "host-secret-value"));
    assert!(!args.contains(&"BWA_TEST_SECRET".into()));

    assert_eq!(
        chdir_value(&args),
        Some(fixture.canonical_project().to_str().unwrap())
    );
    assert!(has_ro_bind(
        &args,
        &fixture.canonical_project(),
        &fixture.canonical_project()
    ));
    assert!(has_ro_bind(
        &args,
        &fs::canonicalize(fixture.home.join("readable-dir")).unwrap(),
        &fixture.home.join("readable-dir")
    ));
    assert!(has_bind(
        &args,
        &fs::canonicalize(fixture.project.join("writable-dir")).unwrap(),
        &fixture.project.join("writable-dir")
    ));
    assert!(has_ro_bind(
        &args,
        &fixture.canonical_program(),
        &fixture.canonical_program()
    ));

    assert!(has_ro_bind(&args, Path::new("/usr"), Path::new("/usr")));
    assert!(!args.windows(3).any(|window| {
        window[0] == "--ro-bind" && (window[1] == "/etc" || window[2] == "/etc")
    }));
    assert!(!args.windows(3).any(|window| {
        window[0] == "--ro-bind" && (window[1] == "/etc/shadow" || window[2] == "/etc/shadow")
    }));

    let env = setenv_map(&args);
    assert_eq!(env.get("PATH").unwrap(), fixture.bin.to_str().unwrap());
    assert_eq!(env.get("HOME").unwrap(), fixture.home.to_str().unwrap());
    assert_eq!(env.get("TMPDIR").unwrap(), "/tmp");
    assert_eq!(
        env.get("PWD").unwrap(),
        fixture.canonical_project().to_str().unwrap()
    );
    assert_eq!(env.get("INHERITED_VAR").unwrap(), "inherited-secret-value");
    assert_eq!(env.get("PATTERN_ONE").unwrap(), "pattern-secret-value");
    assert_eq!(env.get("SET_VAR").unwrap(), "set-value");
    assert!(!env.contains_key("UNSET_VAR"));
    assert!(!env.contains_key("BWA_TEST_SECRET"));

    let separator = args.iter().position(|arg| arg == "--").unwrap();
    assert_eq!(
        args[separator + 1..],
        [
            fixture.canonical_program().to_str().unwrap().to_string(),
            "arg1".to_string(),
            "--flag".to_string(),
        ]
    );
    assert!(args
        .windows(2)
        .any(|window| window[0] == "--argv0" && window[1] == "fakecmd"));
}

#[test]
fn variants_can_remove_a_write_grant_and_network_is_opt_in() {
    let fixture = Fixture::new();
    fixture.write_rule("fakecmd.toml", full_rule());
    let output = fixture.run(&["fakecmd", "--no-write"]);
    assert!(output.status.success());
    let args = capture(&output).args;
    assert!(!args.iter().any(|arg| arg == "--bind"));
    assert!(chdir_value(&args).is_some());

    fixture.write_rule("fakecmd.toml", "readable = [\".\"]\nnetwork = true\n");
    let output = fixture.run(&["fakecmd"]);
    assert!(output.status.success());
    let args = capture(&output).args;
    assert!(!args.iter().any(|arg| arg == "--unshare-net"));
    assert!(!args.iter().any(|arg| arg == "--bind"));
}

#[test]
fn readonly_treats_writable_grants_as_readable_and_keeps_other_settings() {
    let fixture = Fixture::new();
    fixture.write_rule(
        "fakecmd.toml",
        r#"
readable = ["."]
writable = ["writable-dir"]
network = true

[env]
set = { RO_VAR = "kept-value" }

[variant.extra]
includes = ["--extra"]
writable = ["writable-dir", "~/readable-dir"]
"#,
    );

    let output = fixture.run(&["--readonly", "fakecmd", "--extra"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let args = capture(&output).args;

    assert!(!args.iter().any(|arg| arg == "--bind"));
    assert!(has_ro_bind(
        &args,
        &fs::canonicalize(fixture.project.join("writable-dir")).unwrap(),
        &fixture.project.join("writable-dir")
    ));
    assert!(has_ro_bind(
        &args,
        &fs::canonicalize(fixture.home.join("readable-dir")).unwrap(),
        &fixture.home.join("readable-dir")
    ));
    assert!(!args.iter().any(|arg| arg == "--unshare-net"));
    assert_eq!(setenv_map(&args).get("RO_VAR").unwrap(), "kept-value");

    let output = fixture.run(&["fakecmd", "--readonly"]);
    assert!(output.status.success());
    let args = capture(&output).args;
    assert!(has_bind(
        &args,
        &fs::canonicalize(fixture.project.join("writable-dir")).unwrap(),
        &fixture.project.join("writable-dir")
    ));
}

#[test]
fn an_unmatched_command_runs_nothing_without_a_fallback() {
    let fixture = Fixture::new();
    let output = fixture.run(&["fakecmd"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        output.stdout.is_empty(),
        "the program or bwrap was executed"
    );
    assert!(String::from_utf8_lossy(&output.stderr).contains("no rule matches"));
}

#[test]
fn a_fallback_is_consulted_only_when_requested() {
    let fixture = Fixture::new();
    fixture.write_fallback("default", "");

    let output = fixture.run(&["fakecmd"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());

    let output = fixture.run(&["--fallback=default", "fakecmd"]);
    assert!(output.status.success());
    let args = capture(&output).args;
    assert_eq!(
        chdir_value(&args),
        Some(fixture.canonical_project().to_str().unwrap())
    );
}

#[test]
fn config_root_follows_the_xdg_base_directory_rules() {
    let fixture = Fixture::new();
    fixture.write_rule("fakecmd.toml", "readable = [\".\"]\nnetwork = true\n");

    let home_rule = fixture.home.join(".config/bwa/prefixes/fakecmd.toml");
    fs::create_dir_all(home_rule.parent().unwrap()).unwrap();
    fs::write(&home_rule, "readable = [\".\"]\nnetwork = false\n").unwrap();

    // An absolute XDG_CONFIG_HOME wins over the HOME fallback.
    let output = fixture.run(&["fakecmd"]);
    assert!(output.status.success());
    let args = capture(&output).args;
    assert!(!args.iter().any(|arg| arg == "--unshare-net"));

    // Without XDG_CONFIG_HOME, the user config directory falls back to
    // $HOME/.config.
    let output = fixture
        .command(&["fakecmd"])
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let args = capture(&output).args;
    assert!(args.iter().any(|arg| arg == "--unshare-net"));

    // Per the XDG specification, a relative XDG_CONFIG_HOME is ignored.
    let output = fixture
        .command(&["fakecmd"])
        .env("XDG_CONFIG_HOME", "relative")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let args = capture(&output).args;
    assert!(args.iter().any(|arg| arg == "--unshare-net"));
}

#[test]
fn check_config_validates_without_needing_to_run_anything() {
    let fixture = Fixture::new();
    fs::remove_file(fixture.bin.join("bwrap")).unwrap();
    fixture.write_rule("good.toml", "readable = [\".\"]\n");
    let output = fixture.run(&["--check-config"]);
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("configuration is valid"));
    assert!(!String::from_utf8_lossy(&output.stdout).contains("HELPER_SECRET"));

    fixture.write_rule("bad.toml", "typo = true\n");
    let output = fixture.run(&["--check-config"]);
    assert_eq!(output.status.code(), Some(2));
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("unknown field"), "{stderr}");
    assert!(stderr.contains("configuration check failed"), "{stderr}");
}

#[test]
fn init_writes_default_fallback_and_creates_prefixes() {
    let fixture = Fixture::new();
    fs::remove_dir_all(&fixture.config_root).unwrap();
    fs::remove_file(fixture.bin.join("bwrap")).unwrap();

    let output = fixture.run(&["--init"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(fixture.config_root.join("prefixes").is_dir());
    let fallback_path = fixture.config_root.join("fallbacks/default.toml");
    let expected = fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/config/fallbacks/default.toml"),
    )
    .unwrap();
    assert_eq!(fs::read_to_string(&fallback_path).unwrap(), expected);

    // Re-running init does not overwrite an existing user-edited fallback.
    fs::write(&fallback_path, "network = true\n").unwrap();
    let output = fixture.run(&["--init"]);
    assert!(output.status.success());
    assert_eq!(
        fs::read_to_string(&fallback_path).unwrap(),
        "network = true\n"
    );
}

#[test]
fn init_without_a_known_configuration_directory_writes_nothing() {
    let temp = tempdir().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_bwa"))
        .arg("--init")
        .current_dir(temp.path())
        .env_clear()
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("configuration directory"));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);

    let output = Command::new(env!("CARGO_BIN_EXE_bwa"))
        .arg("--init")
        .current_dir(temp.path())
        .env_clear()
        .env("HOME", "relative-home")
        .env("XDG_CONFIG_HOME", "relative-xdg")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(fs::read_dir(temp.path()).unwrap().count(), 0);
}

#[test]
fn explain_lists_sources_without_disclosing_values_and_needs_no_bwrap() {
    let fixture = Fixture::new();
    fixture.write_rule(
        "fakecmd.toml",
        r#"
readable = ["."]
[env]
inherit = ["INHERITED_VAR"]
set = { SET_VAR = "config-secret-value" }
"#,
    );
    fs::remove_file(fixture.bin.join("bwrap")).unwrap();

    let output = fixture.run(&["--explain", "fakecmd"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("Rule file:"), "{stdout}");
    assert!(stdout.contains("Matched prefix: fakecmd"), "{stdout}");
    assert!(stdout.contains("Variant: none"), "{stdout}");
    assert!(stdout.contains("Network: disabled"), "{stdout}");
    assert!(stdout.contains("INHERITED_VAR: inherited"), "{stdout}");
    assert!(stdout.contains("SET_VAR: set by rule"), "{stdout}");
    assert!(stdout.contains("TMPDIR: fixed"), "{stdout}");
    assert!(stdout.contains("PWD: working directory"), "{stdout}");
    assert!(!stdout.contains("inherited-secret-value"), "{stdout}");
    assert!(!stdout.contains("config-secret-value"), "{stdout}");
    assert!(!stdout.contains("host-secret-value"), "{stdout}");
}

#[test]
fn dry_run_prints_a_command_without_invoking_bwrap() {
    let fixture = Fixture::new();
    fixture.write_rule("fakecmd.toml", "readable = [\".\"]\n");

    let output = fixture.run(&["--dry-run", "fakecmd", "with space"]);
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(!stdout.contains("HELPER_SECRET"), "{stdout}");
    assert!(stdout.contains("--unshare-user"), "{stdout}");
    assert!(stdout.contains("--clearenv"), "{stdout}");
    assert!(stdout.contains("'with space'"), "{stdout}");
    assert!(stdout.starts_with(
        fs::canonicalize(fixture.bin.join("bwrap"))
            .unwrap()
            .to_str()
            .unwrap()
    ));
}

#[test]
fn a_missing_bwrap_or_program_fails_closed() {
    let fixture = Fixture::new();
    fixture.write_rule("fakecmd.toml", "readable = [\".\"]\n");
    fs::remove_file(fixture.bin.join("bwrap")).unwrap();
    let output = fixture.run(&["fakecmd"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("bubblewrap"));

    fixture.install_bwrap(0);
    fixture.write_rule("ghost.toml", "");
    let output = fixture.run(&["ghost"]);
    assert_eq!(output.status.code(), Some(127));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("not found"));
}

#[test]
fn the_sandboxed_process_exit_status_passes_through() {
    let fixture = Fixture::new();
    fixture.write_rule("fakecmd.toml", "");
    fixture.install_bwrap(42);
    let output = fixture.run(&["fakecmd"]);
    assert_eq!(output.status.code(), Some(42));
}

#[test]
fn the_separator_keeps_agent_arguments_out_of_bwa_options() {
    let fixture = Fixture::new();
    fixture.write_rule("fakecmd.toml", "");
    let output = fixture.run(&["--", "fakecmd", "--check-config", "--fallback=default"]);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let args = capture(&output).args;
    let separator = args.iter().position(|arg| arg == "--").unwrap();
    assert_eq!(
        args[separator + 1..],
        [
            fixture.canonical_program().to_str().unwrap().to_string(),
            "--check-config".to_string(),
            "--fallback=default".to_string(),
        ]
    );
}

#[test]
fn inherited_file_descriptors_are_closed_before_exec() {
    let fixture = Fixture::new();
    fixture.write_rule("fakecmd.toml", "");
    write_executable(
        &fixture.bin.join("bwrap"),
        "#!/bin/sh\n\
         if [ -e /proc/self/fd/9 ]; then printf 'FD9=open\\n'; else printf 'FD9=closed\\n'; fi\n",
    );

    let script = format!(
        "exec 9>/dev/null\nexec {} fakecmd",
        shell_quote(env!("CARGO_BIN_EXE_bwa"))
    );
    let output = Command::new("/bin/sh")
        .arg("-c")
        .arg(script)
        .current_dir(&fixture.project)
        .env_clear()
        .env("PATH", &fixture.bin)
        .env("HOME", &fixture.home)
        .env("XDG_CONFIG_HOME", &fixture.xdg)
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        String::from_utf8(output.stdout).unwrap().trim(),
        "FD9=closed"
    );
}

#[test]
fn the_checked_in_example_configuration_is_valid() {
    let temp = tempdir().unwrap();
    let examples = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/config");
    std::os::unix::fs::symlink(&examples, temp.path().join("bwa")).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_bwa"))
        .arg("--check-config")
        .env_clear()
        .env("XDG_CONFIG_HOME", temp.path())
        .env("HOME", temp.path())
        .output()
        .unwrap();

    assert!(
        output.status.success(),
        "example configuration is invalid: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(String::from_utf8_lossy(&output.stdout).contains("configuration is valid"));
}
