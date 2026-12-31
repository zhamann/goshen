# Goshen

Goshen is a command-line tool that deploys web apps to the user's own server. `goshen init` writes the app's `goshen.toml` and sets up the server, and `goshen deploy` puts the app online. It's for people with one server and a few apps, so prefer leaving something out to adding a setting for it.

## How it works

- The program runs on the user's computer and does everything on the server through `ssh`. Nothing of Goshen's stays running there except the proxy, which is Caddy. A systemd timer starts each app's nightly backup.
- `src/server/` holds the scripts that run on the server: `inspect.sh`, `logs.sh`, `status.sh` and `variables.sh` only read, `setup.sh` prepares a blank server, `update-proxy.sh` moves it to a newer Caddy, `release.sh` builds a version and moves visitors to it, and `delete.sh` takes an app off the server. `schedule.sh` turns backups on or off, `backup.sh` makes one and `restore.sh` lists, checks and restores them.
- The server keeps no list of apps. Container labels say which app and domain a container belongs to, and `/var/lib/goshen/proxy/sites/<app>.caddy` names the live release, which is the website's container and any workers'. An app with no website has only a comment there. A website, worker or image from another release is a leftover, and `release.sh` removes it.
- `goshen.schema.json` tells editors which settings `goshen.toml` takes. A test makes it from the types in `src/config.rs`, where the `///` lines are the descriptions editors show, and rewrites the file when they differ. Editors read it from `main`, so a new setting shows up there before its release.
- `~/.config/goshen/servers` on the user's computer lists the servers they've used, so `status` and `logs --app` work outside an app's folder. `src/known_servers.rs` owns it. It holds only addresses, and what's on each server always comes from the server. A deploy with a key doesn't add to it.
- An app is a website, workers, databases or any mix of them. The website and workers run from one image, and an app with only databases has none. `web.image` is sent as a one-line Dockerfile, so the server handles it like any other build.
- Labels also say which databases an app has. Each one is a container named `goshen-<app>-<engine>` and a volume named `goshen-<app>-<engine>-<series>`. In a named database, `<engine>` is `postgres.<name>`. A series is the versions that can read the same data, and `src/database.rs` defines it. `web.storage` is handled as one more database, named `storage`. Data that no container uses is kept until someone deletes it.
- `/var/lib/goshen/apps/<app>/backups` has an app's bucket, its key and `run`, the copy of `backup.sh` that the timer runs. A deploy key can't change anything there. The tools it needs, such as `rclone` and `age`, are in the `goshen-backups` image. Raise that image's tag in `archive.sh` when its contents change.
- `common.sh`, `proxy.sh`, `archive.sh`, `databases.sh` and `changes.sh` are joined to the front of the scripts that need them.
- `goshen connect` adds a key to the server that can only run `gate.sh`. It checks each value the key sends, then runs the copies of `inspect.sh` and `release.sh` saved with it. Those copies match the Goshen version in the app's workflow, so raise the version in `Cargo.toml` when a change to either script changes what it's sent.
- `src/server/proxy/Dockerfile` names the version of Caddy, so Dependabot can raise it. A deploy from someone's computer brings the server up to it.
- Each app has its own Docker network, joined only by the proxy and any database the app shares, so apps can't reach each other. The `goshen.links` label on an app's containers says which databases it uses from other apps. Only a deploy from someone's computer can add one.

## Rules

- A deploy that fails at any point leaves the live version serving.
- Never delete or replace an app's data without a person confirming it in a terminal. No flag, piped answer or deploy key can stand in for them. Never delete a backup.
- Treat everything a deploy key sends as hostile. It must never reach a root shell, another app or a delete.
- Only `init` installs software on a server, and only `connect` gives out access to it. A deploy from someone's computer updates the proxy, and a deploy key can't.
- A coding agent can do everything a person can. Each question `init` asks has a flag, and a question nobody answers stops the command and says what to do.
- Secrets never enter the build, a command's arguments or the output.
- Every error says what happened and what to do next, in plain words.

## Commands

- `bin/verify` runs every quick check, stopping at the first failure. Run it after a change and read its whole output. It says how to install a tool it's missing. The pre-push hook and CI run it too.
- `bin/test-server` starts a throwaway container that acts as a blank Ubuntu 24.04 server and runs the real program against it. `bin/test-server 26.04` does the same on 26.04, and CI runs both. It needs Docker and `age`. Run it after changing anything in `src/server/`, `src/backup.rs`, `src/restore.rs`, `src/process.rs`, `src/prompt.rs`, `src/remote.rs`, `src/logs.rs`, `src/status.rs`, `src/known_servers.rs`, `src/source.rs`, `src/init.rs`, `src/connect.rs`, `src/proxy.rs`, `src/deploy_key.rs`, `src/removal.rs`, `src/variables.rs`, `src/delete.rs` or `src/deploy.rs`, or the commands in `docs/databases.md`, which it runs.
- `bin/package` builds the npm package for every platform into `dist/`, using `npm/`. It needs Python and npm. CI installs the result on Linux. GitHub is often short of Macs, so the release workflow tries those after publishing. Install the package CI built on a Mac before a release.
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

## Releases

Land a `chore: release X.Y.Z` pull request that raises the version in `Cargo.toml` and `Cargo.lock`. Once it's on `main`, the release workflow runs CI, publishes to crates.io and npm, and makes the GitHub release. If it fails, re-run it: it skips what's already published. `goshen connect` writes a workflow that installs the same version from npm, so a version has to reach npm.

## Git and pull requests

- Don't merge code from outside contributors until [CONTRIBUTING.md](CONTRIBUTING.md) has a contributor agreement for them to accept.
- All changes land through pull requests; never push to `main`.
- Branch names: `<type>/<short-description>`, e.g. `feat/postgres`.
- PR titles and commit messages follow Conventional Commits (`feat:`, `fix:`, `chore:`, `build:`, `docs:`, `test:`, `refactor:`).
