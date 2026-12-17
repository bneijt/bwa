# Evaluation: bwa against a developer command history

This is a worked example of turning real command usage into bwa rules. The
profiles discussed here live under `examples/config/`, and the history includes
read-only queries, workspace edits, package managers, build tools, network
clients, a coding agent, and Docker.

The general rule used below is: give a command the host paths and network it
actually needs, prefer specific prefixes over broad ones, and leave out commands
where wrapping would not create a meaningful boundary.

## Command-by-command

| Command in the history | Rule | Evaluation |
| --- | --- | --- |
| `git` | `prefixes/git.toml` (existing) | Good fit. Read-only working tree and git configuration, no network. Covers status/show/log/diff-style use. |
| `git commit` | `prefixes/git/commit.toml` (existing) | Good fit. Writes only the project and keeps network off; the `--dry-run` variant removes write access. |
| `cargo` | `prefixes/cargo.toml` and `prefixes/cargo/clean.toml` | Good fit for confinement, but necessarily broad. Build scripts and proc macros execute, the project and Cargo download caches need writes, and dependencies normally need network. Rustup/Cargo shims are readable. Cargo config and credentials are deliberately not exposed; private registries need an explicit extension. The default profile covers subcommands such as build, check, test, and update; `cargo clean` gets only project writes and no network, while `cargo run` keeps writes in the project and mounts the Cargo caches read-only. |
| `vim` | `prefixes/vim.toml` | Good fit. Reads vim configuration and edits the project with no network. Language servers, plugins, or tools that need other host files need extra grants. |
| `mv` | `prefixes/mv.toml` | Good fit. With only the current directory writable, the command cannot move files into the home directory or system paths. |
| `ssh` | `prefixes/ssh.toml` (existing) | Workable policy: network, read-only `~/.ssh`, `/etc/ssh` client config, no project access, and the inherited terminal. It is read-only over `~/.ssh`, so `known_hosts` cannot be updated, and the agent socket is not exposed. See workstation follow-ups below. |
| `aws sso login` | `prefixes/aws/sso/login.toml` | Useful if the credentials and caches are bounded. Network is required; `~/.aws` is read-only except the SSO and CLI cache directories. The browser flow needs a desktop session, so use `--use-device-code` or the printed URL. Cache directories must already exist. |
| `docker run -it --rm` | none | Poor fit. The Docker client must talk to a daemon; if the daemon socket is exposed, the daemon can bind-mount arbitrary host paths and do work outside the sandbox. The sandbox cannot constrain what the daemon does. Run Docker outside bwa. |
| `tar -tf` | `prefixes/tar.toml` | Good fit. Read-only project access and no network. Extraction would need a writable destination and is intentionally not granted by this rule. |
| `uv venv` | `prefixes/uv/venv.toml` | Good fit. Project and uv cache are writable; configuration and an existing uv-managed Python are readable; network is available for resolvable dependencies. Installing a new uv-managed Python is not granted. |
| `uv lock` | `prefixes/uv/lock.toml` | Good fit. Allows `uv.lock`/project writes, uv cache writes, and network resolution. |
| `uv add 'urllib3'` | `prefixes/uv/add.toml` | Same access as locking, appropriate because the command also updates project metadata and the environment. |
| `uv export` | `prefixes/uv/export.toml` | Functionally matches the bare command, which may re-lock first. It therefore has the same write/network grant as `uv lock`. `--frozen`/`--locked` would allow a stricter policy if those variants were added. |
| `prek run --all-files` | `prefixes/prek/run.toml` | Useful but coarse. Hooks are arbitrary project code; they need to modify the project, download/cache environments and toolchains, and usually use the network. Hook-specific toolchains may require more paths. |
| `opencode -c` | none | Poor fit for per-command bwa. The agent launches arbitrary commands itself; those subprocesses do not pass through bwa again and inherit the agent's one policy. A useful opencode rule would have to grant broad workspace, state, toolchain, and network access. Prefer wrapping each command the agent executes at the harness boundary. |
| `osv-scanner` | `prefixes/osv-scanner.toml` | Good fit. Read-only project, network to OSV.dev, and no host writes. The local offline database is not exposed. |
| `pacman -Qi shiboken6` | `prefixes/pacman.toml` | Good fit. Read-only pacman configuration and package database, no network. The same rule prevents installs or database updates. |
| `stack build` | `prefixes/stack/build.toml` | Good fit, with a broad toolchain state grant. The project and Stack roots are writable, Stack config is readable, and network is enabled. A GHC installed through a separate toolchain manager may need reading that manager's directory. |
| `journalctl -f` | `prefixes/journalctl.toml` | Good fit. Grants only read access to the journal directories and journald/machine-id configuration, and no project or network. Actual access still follows host permissions. |
| `mkdir` | `prefixes/mkdir.toml` | Good fit. Writes are confined to the current directory. |
| `openssl genrsa` | `prefixes/openssl/genrsa.toml` | Good fit. Writes the generated key to the current directory or stdout, with no home or network access. The rule is specific to `openssl genrsa`, not to all OpenSSL commands. |
| `hurl` | `prefixes/hurl.toml` | Good fit for read-only executions that fetch HTTP resources. Project and Hurl user configuration are readable and network is enabled. Report/download output would need an additional write grant. |
| `npm audit` | `prefixes/npm/audit.toml` | Good fit. Reads the project and npm registry configuration, uses the network, and redirects npm's cache into the private `/tmp`, avoiding a writable host `~/.npm`. Installs/fixes are not allowed by this rule. |
| `npm tree` | none | `npm tree` is not a standard npm subcommand (npm 12 reports "Unknown command: tree"). Use `npm ls`/`npm list`. If it is an alias or function in an interactive shell, it is expanded before bwa sees the command; bwa only matches the literal argv tokens. |
| `man curl` | `prefixes/man.toml` | Good fit. Manual pages and pager come from the `/usr` baseline; only optional man configuration/cache paths are added read-only. No project access is granted. |
| `python` | `prefixes/python.toml` | A deliberately conservative profile: project and common user/uv library paths are readable, but Python cannot write or use the network. Useful for the REPL and read-only scripts. It is not a general development profile; add grants for output or package installation. |
| `terraform init` | `prefixes/terraform/init.toml` | Good fit for a typical local-backend initialization. The project and `~/.terraform.d` are writable, Terraform CLI config is readable, and network is enabled for providers/modules. Remote-backend or cloud credentials would need explicit additional grants. |

## What the history shows

- Low-risk commands with narrow needs are the easiest wins: `tar -tf`, `pacman
  -Qi`, `man curl`, `mkdir`, `mv`, `openssl genrsa`, and read-only `git` use.
- Build and package tools (`cargo`, `stack build`, `uv add`, `terraform init`,
  `prek run`) run third-party code. bwa still gives a real boundary around the
  project and the caches, but network and dependency-cache writes are part of
  normal operation. Treat those rules as trust decisions about the project.
- Commands that talk to a service with host privileges are different. Docker is
  the clearest example: exposing the daemon socket delegates host-level power
  out of the sandbox.
- Interpreter/agent commands (`python`, `opencode`) amplify whatever files and
  environment they are given. A narrow `python` profile is still useful for
  read-only work; an agent needs the same decision at the level where it starts
  its child commands.

## Commands intentionally without a rule

- **`docker run -it --rm`**: no meaningful sandbox boundary while Docker's
  daemon is usable. Granting `/var/run/docker.sock` (or a rootless socket)
  lets the client ask the daemon to do privileged things; the issue is the
  daemon, not the CLI's terminal.
- **`opencode -c`**: bwa policies are selected once for the outer process.
  Commands started by an AI coding agent are not re-matched against
  `prefixes/*.toml`; they inherit opencode's mounts. Wrapping opencode can only
  be a coarse container around the agent, not a per-command policy, and the
  agent generally needs broad toolchain access. Wrap the individual tool
  invocations at the harness layer instead.
- **`npm tree`**: not an npm subcommand. bwa should not invent a prefix rule
  for a command that npm itself rejects. Shell aliases/functions are not
  visible to bwa either.

## Workstation-specific follow-ups

- The `ssh` rule inherits `SSH_AUTH_SOCK` but does not mount its socket. On the
  workstation that inspired this example the socket is
  `/run/user/1000/gcr/ssh`; adding `/run/user/1000/gcr` to `readable` would make
  the agent usable. The path includes a UID, so it was not put in the portable
  example. To let ssh add new host keys, also grant
  `writable = ["~/.ssh/known_hosts"]` (create the file first).
- Network git operations such as `fetch`, `pull`, `push`, and `clone` have no
  rule. They need network, project writes, and possibly SSH/credential-helper
  access. Add explicit longer prefixes rather than giving `git.toml` network
  and write access.
- The AWS SSO browser flow is a desktop feature. Use `--use-device-code` (or
  copy the printed URL) with this sandbox. Create `~/.aws/sso/cache` and
  `~/.aws/cli/cache` once outside bwa if they do not exist yet.
- If Cargo's configuration or private-registry credentials are needed, add the
  specific files under `~/.cargo` read-only. The current profile intentionally
  keeps them out of reach from build scripts.
- If Stack uses a GHC installed by GHCup, or Terraform uses credentials for a
  remote backend, those paths and environment variables need explicit
  additions for the affected projects.
- `prek` hooks may use toolchains or caches not covered by the example. Add
  only what the hooks need; each additional path is also available to every
  hook.

These rules are examples, not fixtures for every project layout. Missing path
grants are skipped, so initial runs may reveal paths that need to be added.
`cargo test` validates the checked-in TOML syntax; it does not prove that every
tool is happy with the resulting view of the filesystem.
