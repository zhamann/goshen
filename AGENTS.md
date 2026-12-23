# Goshen

Goshen is a command-line tool, `goshen`, that puts the app in a Git repo live on a server its owner controls. `goshen.toml` in the repo says what the app needs. `goshen init` writes that file and prepares the server, and `goshen deploy` ships the app. It's for people with one server and a few apps, so prefer leaving something out to adding a setting for it.

## How it works

- The program runs on the user's computer and does everything on the server through `ssh`. Nothing of Goshen's stays running there except the proxy, which is Caddy.
- `src/server/` holds the scripts that run on the server: `inspect.sh` only reads, `setup.sh` prepares a blank server, and `release.sh` builds a version and moves visitors to it.
- The server keeps no list of apps. Container labels say which app and domain a container belongs to, and `/var/lib/goshen/proxy/sites/<app>.caddy` says which container is live. A container or image that file doesn't name is a leftover, and `release.sh` removes it.
- Labels also say which databases an app has. Each one is a container named `goshen-<app>-<engine>` and a volume named `goshen-<app>-<engine>-<series>`. A series is the versions that can read the same data, and `src/database.rs` defines it. Data that no container uses is kept until someone deletes it.
- `common.sh` and `databases.sh` are joined to the front of the scripts that need them.
- Each app has its own Docker network, joined only by the proxy, so apps can't reach each other.

## Rules

- A deploy that fails at any point leaves the live version serving.
- Never delete an app's data without a person confirming it.
- `init` is the only command that installs anything on a server.
- A coding agent can do everything a person can. Each question `init` asks has a flag, and a question nobody answers stops the command and says what to do.
- Secrets never enter the build, a command's arguments or the output.
- Every error says what happened and what to do next, in plain words.

## Commands

- `bin/verify` runs every quick check, stopping at the first failure. Run it after a change and read its whole output. It says how to install a tool it's missing. The pre-push hook and CI run it too.
- `bin/test-server` starts a throwaway container that acts as a blank Ubuntu 24.04 server and runs the real program against it. `bin/test-server 26.04` does the same on 26.04, and CI runs both. It needs Docker. Run it after changing anything in `src/server/`, `src/remote.rs`, `src/source.rs`, `src/init.rs`, `src/removal.rs` or `src/deploy.rs`, or the Postgres commands in `README.md`, which it runs.
- `rust-toolchain.toml` pins the compiler for development and CI. `rust-version` in `Cargo.toml` is the oldest Rust that `cargo install goshen` works on. Raise it only when a dependency needs a newer one.
- `git config core.hooksPath .githooks`, once per clone, turns on the Git hooks.

## Code

- Rust (2024 edition), one crate at the repo root. Server scripts are Bash and pass shellcheck.
- No comments, apart from a single-line `WARNING:` for a hazard someone will step on again. Make the code explain itself with names, types and small functions. Reasons go in the pull request.
- Parse anything from outside (settings, answers, the server's output) into checked values instead of trusting its shape.
- Don't silence a lint. If one is wrong for Goshen, say so in the pull request.

## Tests

- Use the real implementation. `tests/cli.rs` runs the built program without a server, and `tests/server.rs` runs it against the throwaway one.
- Never point a test at a real server. Apps, domains and addresses in tests and docs are made up.
- Put unit tests beside their subject (`#[cfg(test)]` in the module).

## Git and pull requests

- Don't merge code from outside contributors until [CONTRIBUTING.md](CONTRIBUTING.md) has a contributor agreement for them to accept.
- All changes land through pull requests; never push to `main`.
- Branch names: `<type>/<short-description>`, e.g. `feat/postgres`.
- PR titles and commit messages follow Conventional Commits (`feat:`, `fix:`, `chore:`, `build:`, `docs:`, `test:`, `refactor:`).
