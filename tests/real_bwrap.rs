//! End-to-end policy tests using the real bubblewrap executable.
//!
//! They are ignored by default because they require a kernel and installation
//! that allow bwrap to create its namespaces. Run them in a normal login shell:
//!
//!     cargo test --test real_bwrap -- --ignored

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use tempfile::tempdir;

struct SandboxFixture {
    _temp: tempfile::TempDir,
    xdg: PathBuf,
    config_root: PathBuf,
    home: PathBuf,
    project: PathBuf,
}

impl SandboxFixture {
    fn new() -> Self {
        let temp = tempdir().unwrap();
        let xdg = temp.path().join("xdg");
        let config_root = xdg.join("bwa");
        let home = temp.path().join("home");
        let project = temp.path().join("project");
        fs::create_dir_all(config_root.join("prefixes")).unwrap();
        fs::create_dir_all(config_root.join("fallbacks")).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        Self {
            _temp: temp,
            xdg,
            config_root,
            home,
            project,
        }
    }

    fn write_sh_rule(&self, contents: &str) {
        fs::write(self.config_root.join("prefixes/sh.toml"), contents).unwrap();
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_bwa"));
        command.current_dir(&self.project);
        command.env_clear();
        command.env(
            "PATH",
            std::env::var_os("PATH").expect("real-bwrap tests need a host PATH"),
        );
        command.env("HOME", &self.home);
        command.env("XDG_CONFIG_HOME", &self.xdg);
        command.env("BWA_REAL_SECRET", "must-not-reach-command");
        command.args(args);
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(args).output().unwrap()
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn quote_path(path: &Path) -> String {
    shell_quote(&path.to_string_lossy())
}

#[test]
#[ignore = "requires a working bwrap and permission to create namespaces"]
fn cwd_is_read_only_until_writable_is_granted() {
    let fixture = SandboxFixture::new();
    fixture.write_sh_rule("");

    let output = fixture.run(&["sh", "-c", "printf hello > created"]);
    assert!(
        !output.status.success(),
        "write unexpectedly succeeded: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!fixture.project.join("created").exists());

    fixture.write_sh_rule("writable = [\".\"]\n");
    let output = fixture.run(&["sh", "-c", "printf hello > created"]);
    assert!(
        output.status.success(),
        "write failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        fs::read_to_string(fixture.project.join("created")).unwrap(),
        "hello"
    );
}

#[test]
#[ignore = "requires a working bwrap and permission to create namespaces"]
fn unlisted_home_files_and_unspecified_environment_are_hidden() {
    let fixture = SandboxFixture::new();
    fixture.write_sh_rule("");

    let secret = fixture.home.join("private.txt");
    fs::write(&secret, "private").unwrap();

    let script = format!(
        "if [ -e {} ]; then exit 12; fi; \
         if [ -n \"${{BWA_REAL_SECRET:-}}\" ]; then exit 13; fi; \
         exit 0",
        quote_path(&secret)
    );
    let output = fixture.run(&["sh", "-c", &script]);
    assert!(
        output.status.success(),
        "escape check failed with {:?}: stdout={} stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "requires a working bwrap and permission to create namespaces"]
fn configured_readable_paths_are_readable() {
    let fixture = SandboxFixture::new();
    let readable = fixture.home.join("visible.txt");
    fs::write(&readable, "visible").unwrap();
    fixture.write_sh_rule("readable = [\"~/visible.txt\"]\n");

    let script = format!("test \"$(cat {})\" = visible", quote_path(&readable));
    let output = fixture.run(&["sh", "-c", &script]);
    assert!(
        output.status.success(),
        "readable grant failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "requires a working bwrap and permission to create namespaces"]
fn tmp_is_private_and_writable() {
    let fixture = SandboxFixture::new();
    fixture.write_sh_rule("");

    let host_file = tempfile::Builder::new()
        .prefix("bwa-real-tmp-")
        .tempfile_in("/tmp")
        .unwrap();
    let script = format!(
        "printf 'private\\n' > /tmp/bwa-real-check && \
         read value < /tmp/bwa-real-check && \
         [ \"$value\" = private ] && \
         [ ! -e {} ]",
        quote_path(host_file.path())
    );
    let output = fixture.run(&["sh", "-c", &script]);
    assert!(
        output.status.success(),
        "private /tmp check failed: stdout={} stderr={}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
#[ignore = "requires a working bwrap and permission to create namespaces"]
fn an_interactive_command_keeps_the_controlling_terminal() {
    let fixture = SandboxFixture::new();
    fixture.write_sh_rule("");

    let bwa = env!("CARGO_BIN_EXE_bwa");
    let inner = "test -t 0 && test -c /dev/tty";
    let command_line = format!("{} sh -c {}", shell_quote(bwa), shell_quote(inner));

    let output = Command::new("script")
        .args(["-q", "-e", "-c", &command_line, "/dev/null"])
        .current_dir(&fixture.project)
        .env_clear()
        .env(
            "PATH",
            std::env::var_os("PATH").expect("real-bwrap tests need a host PATH"),
        )
        .env("HOME", &fixture.home)
        .env("XDG_CONFIG_HOME", &fixture.xdg)
        .output()
        .expect("the interactive test needs the util-linux 'script' utility");

    assert!(
        output.status.success(),
        "terminal was not inherited: status={:?} stdout={} stderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
