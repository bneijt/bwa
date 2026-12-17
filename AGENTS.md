# AGENTS.md

`bwa` is a single-crate Linux CLI that maps literal command-prefix rules under
`$XDG_CONFIG_HOME/bwa` (or `~/.config/bwa`) to bubblewrap (`bwrap`) sandboxes.
`README.md` is the detailed behavior/schema contract; `examples/config/` holds
reference rules and `docs/command-history.md` explains their policy rationale.

## Commands

- Build/check/test: `cargo test` (unit tests plus `tests/cli_integration.rs`).
- Single test: `cargo test <name>` or `cargo test --test cli_integration <name>`.
- Real-bubblewrap suite: `cargo test --test real_bwrap -- --ignored`. It is
  ignored by default because it needs a working `bwrap` with namespace
  permissions; normal tests use a fake `bwrap` script and need no namespaces.
- Validate rule trees without running commands: `bwa --check-config` (uses the
  caller's XDG config root; set `XDG_CONFIG_HOME` to target `examples/config`).

## Architecture and invariants

- Pipeline is `cli` -> `selection` (longest literal prefix, else fallback) ->
  `config` (variant merge/defaults) -> `env` -> `mounts` -> `plan` -> `exec`;
  `render` handles `--explain` and `--dry-run`.
- Fail closed: missing/broken config, missing `bwrap`, or planning errors must
  never run the command unwrapped. `bwa` errors exit 2; missing/non-executable
  program exits 127; command status/signals pass through.
- `exec::run` deliberately `exec`s `bwrap` in place (no wrapper process), clears
  the helper environment, and closes inherited FDs above stderr before exec.
  Do not replace this with a spawned child or drop those steps.
- CLI options are only recognized before the first non-option token; everything
  after `--` (or the program token) is passed through unchanged. Preserve this
  boundary so untrusted commands cannot inject bwa options.
- Prefix rule path components are literal argv tokens, no wildcards, and rules
  do not inherit from parent files. Variants use literal argument-token
  `includes`; highest include count wins and ties are errors.
- `RawRule`/`RawVariant` reject unknown TOML fields. Rule paths are literal
  host paths, missing grants are skipped; `readable` defaults to `["."]`, so
  the working directory is exposed read-only unless explicitly replaced.

## Testing quirks

- `tests/cli_integration.rs` builds fixtures in temp dirs with a fake `bwrap`
  and `fakecmd`, and invokes the binary with a cleared environment. Keep test
  assertions independent of the host environment.
- `--explain` must not reveal environment values or require `bwrap`;
  `--dry-run` does print values and is intentionally sensitive.
- When changing CLI/config semantics, update `README.md`, examples, and tests
  together; the README is the user-facing specification.
