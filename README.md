# bwa — bubblewrap anything

`bwa` is a Linux command-line wrapper that chooses a
[bubblewrap](https://github.com/containers/bubblewrap) (`bwrap`) sandbox policy
from the literal prefix of a command. It is meant to be used by a trusted
harness in front of commands supplied by an LLM or another untrusted source.

For example, with the example configuration installed, `bwa git commit` runs
`git commit` with write access to the current directory, read-only access to
the git configuration, and no network access.

bwa does not decide what a program needs. You describe that in TOML rules. bwa
compiles those rules into a bwrap invocation, makes the sandbox fail closed,
and never runs a command unwrapped when configuration or bubblewrap is missing.

## Requirements

- Linux
- bubblewrap (`bwrap`) installed and able to create its namespaces for the
  invoking user
- Stable Rust to build bwa

The installed binary is also named `bwa`. On some distributions that name
already belongs to the Burrows-Wheeler Aligner, so a system-wide installation
can shadow that program. Put bwa somewhere earlier in `PATH` only if that
shadowing is intentional.

## Build and install

```sh
cargo build --release
cargo install --path .
```

Start with a simple fallback configuration only:

```sh
bwa --init
```

Then consider copying more rules from the examples:
```sh
cp -r examples/config/prefixes/* "${XDG_CONFIG_HOME:-$HOME/.config}/bwa/prefixes/"
```

The examples are starting points. In particular, a rule only grants what it
lists. The tree also includes rules derived from a developer workstation's
command history—covering tools such as Cargo, uv, prek, Terraform, AWS SSO,
and npm—plus an evaluation of when wrapping is not worthwhile, in
[docs/command-history.md](docs/command-history.md). Review and remove rules
you do not use.

## Calling bwa from a harness

The caller chooses bwa's own options; the untrusted command contributes only
its program and arguments. To make that boundary explicit, put a fixed `--`
before the untrusted part:

```text
bwa [bwa options] -- <program> [args...]
```

For example, a harness that decides to use the `default` fallback can invoke:

```text
bwa --fallback=default -- <program> [args...]
```

Do not splice untrusted text into the part of a command line before `--`.
Everything after the first non-option token (and therefore everything after
the explicit `--`) is passed through unchanged. This prevents an agent from
supplying bwa options such as `--fallback`.

The convenience form `bwa git commit` is fine for interactive use and for
harnesses that pass agent-supplied words only as separate, untrusted tokens
after the trusted option section.

bwa never parses a shell command string. Pipes, redirection, substitutions,
and quoting are interpreted by whatever shell you use before bwa starts. A
rule for `sh` would apply to an entire shell and is necessarily broad. Prefer
giving the agent an argv-style execution interface and matching the actual
program.

## Command line

```text
bwa [--fallback=<name>] [--readonly] [--dry-run | --explain] [--] <program> [args...]
bwa --check-config
bwa --init
bwa --help
bwa --version
```

bwa options are recognized only before `<program>`. The first non-option token
starts the command; all later tokens are arguments, even if they look like bwa
options. Use `--` when the program itself starts with a dash.

### `--fallback=<name>`

If no prefix rule matches, load `fallbacks/<name>.toml` from the configuration
directory. The fallback is never consulted when a prefix rule matches, and the
flag has no effect in that case. If no rule matches and no usable fallback is
given, bwa exits with an error without running anything.

The fallback file uses the same profile schema as a rule, including variants.
Because there is no prefix, variant triggers for a fallback are matched against
the arguments after the program token.

### `--readonly`

Treat every configured writable path as a readable path instead and leave the
writable grant list empty. All other settings, including the selected rule or
fallback, variant, network policy, and environment, are unchanged. This also
applies to grants introduced by the selected variant.

### `--dry-run`

Print the shell-quoted bwrap invocation that would be executed, then exit
without running it. This includes the final child environment, which can
contain secrets copied from the host. Treat its output as sensitive.

### `--explain`

Show the selected rule file, matched prefix or fallback, chosen variant,
network decision, starting directory, program resolution, mount policy
(including skipped missing grants and the automatically exposed executable),
and final environment variable names with their sources. It does not print
environment values and does not run anything or require bwrap.

`--explain` and `--dry-run` are mutually exclusive.

### `--check-config`

Validate every `*.toml` under `prefixes/` recursively and every top-level
`*.toml` under `fallbacks/`. It reports parse errors, unknown fields, bad
environment patterns, invalid variant triggers, and similar static problems,
then exits with status 2 if any were found. It does not require a command or
bwrap and does not check whether path grants currently exist. A variant-trigger
tie depends on the actual arguments, so those ties are reported when a command
is matched.

Normal invocations parse only the rule or fallback that is selected; an
unrelated broken rule does not prevent a command from running.

### `--init`

Create the configuration layout under the XDG configuration root: the
`prefixes/` directory and `fallbacks/default.toml` with the documented example
fallback. An existing `fallbacks/default.toml` is left unchanged. If no
configuration directory can be determined from an absolute `XDG_CONFIG_HOME`
or `HOME`, `--init` writes nothing and exits with status 2. It does not require
a command or bwrap.

### Exit status

- A real command's exit status and signals pass through bwrap. bwa replaces
  itself with bwrap, so it does not add a wrapper process around the command.
- bwa's own command-line, configuration, planning, and bwrap-launch errors exit
  with status 2.
- A program that cannot be found or is not executable exits with status 127.
- bwrap setup failures are failures reported by bwrap; bwa never retries
  without a sandbox.

## Configuration

The configuration root is resolved under the XDG Base Directory Specification
with a `bwa` prefix:

```text
$XDG_CONFIG_HOME/bwa     if XDG_CONFIG_HOME is set to an absolute path
$HOME/.config/bwa        otherwise
```

```text
$CONFIG/
  prefixes/
    git.toml                    prefix: git
    git/
      commit.toml               prefix: git commit
  fallbacks/
    default.toml                --fallback=default
    readonly.toml               --fallback=readonly
```

A prefix rule's path below `prefixes/`, minus the final `.toml`, is a sequence
of literal argv tokens. Files and directories may coexist at the same node, so
a rule for `git` and a longer rule for `git commit` can both exist.

Matching uses the longest exact token prefix:

- `git commit -m message` matches `prefixes/git/commit.toml`.
- `git -C worktree commit` matches `prefixes/git.toml`, not
  `prefixes/git/commit.toml`, because `-C` is not the next token in the path.
- Tokens are compared literally; there are no wildcards.
- A token containing `/`, or equal to `.` or `..`, is not a legal rule
  component. A path-qualified invocation such as `/usr/bin/git` therefore
  cannot match a rule and needs a fallback. Flags and subcommands are never
  rewritten or guessed.

Rules do not inherit from other rule files. A longer prefix uses only its own
file. Use variants inside the file when behavior should change depending on
arguments.

### Base rule fields

```toml
# prefixes/git/commit.toml
readable = [".", "~/.gitconfig", "~/.config/git"]
writable = ["."]
network = false

[env]
inherit = ["GIT_EDITOR"]
inherit_patterns = ["LC_*"]
set = { GIT_TERMINAL_PROMPT = "0" }
unset = ["PAGER"]

[variant.dry-run]
includes = ["--dry-run"]
writable = []
```

| Field | Default | Meaning |
| --- | --- | --- |
| `readable` | `["."]` | Host paths mounted read-only. Setting the field replaces the default list. `readable = []` removes the working directory entirely. |
| `writable` | `[]` | Host paths mounted read-write. A writable path is also readable. |
| `network` | `false` | When false, the command gets a separate network namespace. When true, it shares the host network. |
| `env.inherit` | `[]` | Exact host environment variable names to copy. |
| `env.inherit_patterns` | `[]` | Glob patterns matched against host environment variable names. |
| `env.set` | `{}` | Literal environment values to set. |
| `env.unset` | `[]` | Names to remove after inheritance and setting. |
| `variant.<name>` | none | Parameter-specific overrides; see below. |

Unknown fields are errors. Empty path entries, bad environment names, invalid
globs, duplicate triggers, and unsupported tilde forms are errors too.

#### Paths

- An absolute path is used as written.
- A path beginning with `~/` (or exactly `~`) is relative to the caller's
  `HOME`. Other forms such as `~user/path` are rejected.
- Other paths are relative to the caller's working directory.
- Paths are literal: no globs or variable expansion. A path may name a file or
  a directory. Its source is resolved on the host, but it is mounted at the
  same absolute path named by the rule; destinations are never remapped.
- A path that does not exist is silently skipped. Any other filesystem error is
  a failure. `--explain` lists skipped grants.
- Read-only mounts are applied first (the fixed baseline, then rule-readable
  paths), followed by writable mounts, parents before children. Writable access
  wins any overlap, including an explicitly named part of the baseline. Rules
  cannot remove baseline paths. There is no deny/hide rule.
- Rule paths are trusted policy, not input validation. Do not grant write
  access to your configuration directory, your shell startup files, or the
  private keys you intend to protect.

#### Working directory

The caller's working directory is the default read-only grant. It is available
to the command only when it is exposed by a host bind (including that default),
or an ancestor of it is, or when it is `/`. If it is not exposed, the command
starts in `/`.

A private `/tmp` or synthesized parent directory does not count as exposing the
caller's directory. For example, a rule with `readable = ["~/.ssh"]` does not
expose the project you ran bwa from, so its command starts in `/`.

#### Variants

A variant inherits its file's base profile and overrides selected fields:

```toml
[variant.dry-run]
includes = ["--dry-run"]
writable = []
```

- `includes` is required, must be nonempty, must not contain duplicates, and
  lists literal argument tokens. All of them must occur somewhere after the
  matched prefix, in any order.
- Matching is a plain argument-token comparison. It does not parse flags:
  `git commit -m --dry-run` contains the token `--dry-run` even though it is a
  message value. Do not make extra access depend on a trigger unless any
  command able to produce that argument should receive that access.
- The matching variant with the largest number of includes wins. Lower
  specificity matches are ignored. Two matching variants with the same highest
  count are an error naming the file and variants; add a more specific combined
  variant.
- The chosen variant is merged over the base before defaults are applied.
  Arrays and scalars replace; tables merge recursively. A variant can replace
  `readable`, and can override one env field without restating the others.
  `env.set` entries merge by name; use `env.unset` to remove something.
- Variants cannot contain nested variants. A fallback supports the same
  variants.

Examples use variants to remove write access for `git commit --dry-run`; a
variant can also add a grant only for a particular command form.

#### Environment

The built-in default environment copies, when present on the host:

```text
PATH HOME USER LOGNAME SHELL TERM COLORTERM LANG TZ EDITOR VISUAL PAGER
and LC_* locale variables
```

It also sets `TMPDIR=/tmp`. Variables such as `SSH_AUTH_SOCK`,
`XDG_RUNTIME_DIR`, `LD_*`, desktop/session variables, toolchain-specific paths,
and credentials are not copied by default. Config arguments do not expand
variables.

The effective environment is built in this order:

1. the built-in defaults;
2. `env.inherit` and `env.inherit_patterns` from the rule (missing host names
   are skipped);
3. `env.set`;
4. `env.unset`.

bwrap then sets `PWD` to the sandbox's starting directory. That value is
authoritative: a rule can neither unset `PWD` nor redirect it with `env.set`.
`--explain` reports it as coming from the working directory.

Patterns are matched against names, not values. `inherit_patterns = ["*"]`
copies the whole host environment and is intentionally discouraged; it can
expose credentials and can override the fixed `TMPDIR` if the host has one.
`--explain` shows the final names and sources without values; `--dry-run` shows
the values.

The child environment is passed with bwrap's clear-environment and
set-environment options. bwrap itself is launched with an empty environment, so
a copied variable such as `LD_PRELOAD` cannot affect the bwrap helper. Values
set this way are visible in the bwrap command line to processes running as the
same user.

### Fallbacks

`--fallback=default` reads `$CONFIG/fallbacks/default.toml`. A fallback has no
prefix; its base profile applies when no rule matched. A fallback name is one
path component. It can use the same fields and variants as a rule. A missing
fallback file is an error. The fallback is not loaded automatically, so there
is no implicit "allow everything" path.

## What the sandbox contains

Every command starts from an otherwise empty root with this fixed read-only
baseline:

- `/usr`, plus the host's program and library roots for `/bin`, `/sbin`,
  `/lib`, and `/lib64` when they exist (source symlinks are resolved while the
  mounts appear at the usual paths).
- Only selected system data, when present: the dynamic loader cache and
  configuration, NSS and account files, DNS files, public CA certificates and
  OpenSSL configuration, time-zone files, terminfo, and `/etc/alternatives`.
  This is not a bind of `/etc`. Paths such as `/etc/shadow`,
  `/etc/ld.so.preload`, `/etc/ssl/private`, and `/etc/machine-id` are not
  included.
- A private `/proc` for the isolated PID namespace, a minimal `/dev` provided
  by bwrap, and a fresh private `/tmp`.

There is no `/sys`, `/run`, `/var`, `/opt`, or home directory unless a rule
grants it. The baseline is not configurable and remains visible even when a
rule sets `readable = []`.

The target is a conventional Linux filesystem layout. On a non-FHS system,
explicit grants can still expose paths, but there is no automatic equivalent
of the `/usr` baseline.

bwa requests separate user, PID, IPC, and UTS namespaces, and a separate network
namespace unless `network = true`. `network = true` means the host network, not
a filtered subset. There is no seccomp profile, firewall, or per-destination
network control.

The program is resolved on the host using bwa's own `PATH`, not the rule's
environment. It is executed by its canonical absolute path with its originally
typed token as `argv[0]`. If no existing mount exposes the executable file, bwa
adds a read-only bind of exactly that file. It does not automatically expose
its directory, interpreter, or shared libraries; grant those in the rule when
needed. A symlink used to find the program resolves to the real file, which is
the file bwa runs and exposes.

The controlling terminal and standard input/output are inherited. bwa does not
allocate a PTY and does not add a new terminal session, so interactive CLI
programs such as pagers and ssh can work. This also means the command shares
the terminal with you. Do not use bwa this way for commands whose terminal
output or control sequences you do not trust. There is no desktop, display,
D-Bus, audio, or GPU integration; ordinary path and environment grants apply
if you choose to expose such resources yourself.

## Security notes

- Configuration is trusted; command arguments are not. The harness must keep
  bwa's options out of untrusted control, using `--` as shown above.
- Rule selection and variant selection are driven by the command's arguments.
  Any extra access attached to a flag can be requested by a command that
  supplies that flag. Variants are policy granularity, not an authentication
  mechanism.
- The sandbox is an allow-list for host paths but not a redaction system. A
  mounted directory exposes everything inside it, including dotfiles and
  secrets. There is no per-file deny rule.
- The default read-only grant is the entire directory bwa is run from. Run it
  from a narrow project directory, not from your home directory or `/`, when
  those trees contain material the command should not read. Because grants are
  applied after the baseline, a grant covering `/`, `/proc`, `/dev`, or `/tmp`
  (including the default grant when the working directory is one of those
  paths) replaces that baseline view, so private `/proc`, `/dev`, or `/tmp` is
  not preserved in that case.
- The terminal is shared by default. Without additional measures such as a
  new session or seccomp filtering, a sandboxed program attached to a terminal
  may be able to affect that terminal. This design intentionally favors
  interactive use; run non-interactively when that is not acceptable.
- `network = true` shares the host network. `network = false` removes network
  connectivity but is not a substitute for protocol-level sandboxing.
- `--dry-run` can expose secret environment values. `--explain` avoids values
  but still reveals paths and variable names.
- bwa itself needs no root privilege and is not setuid. It relies on bwrap to
  establish the sandbox. If bwrap cannot do so, execution fails.
- Before replacing itself with bwrap, bwa closes every inherited file
  descriptor above stderr. The helper and the sandboxed command receive only
  standard input, output, and error, never arbitrary harness descriptors.

## Out of scope

This version does not infer a program's needs from its behavior, hide or remap
paths, manage writable overlays, share rule fragments between files, filter
network destinations, provide a desktop sandbox, support non-Linux hosts, or
offer an unsandboxed execution mode.

## Tests

```sh
cargo test
```

This runs unit tests and integration tests against a fake `bwrap` helper. The
fake helper verifies the generated arguments, the clean helper environment, the
child environment expressed through bwrap options, fail-closed behavior, and
exit-status pass-through without needing kernel namespaces.

The tests that exercise real bubblewrap are ignored by default because they
need a host where bwrap can create namespaces:

```sh
cargo test --test real_bwrap -- --ignored
```
