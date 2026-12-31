# Goshen

Goshen is an open-source command-line tool that deploys web apps to your own server. Point it at a fresh Ubuntu server, and it installs Docker, starts your database, sets up HTTPS and puts the app online.

![A goshen.toml for a made-up bookshop, with its server, domain, migration command, two workers, Postgres, Redis and a backup bucket](https://raw.githubusercontent.com/zhamann/goshen/main/docs/screenshots/goshen-toml.webp)

Everything it needs to know is in one file, `goshen.toml`:

```toml
name = "my-app"
server = "203.0.113.10"

[web]
domain = "myapp.com"
migrate = "npm run migrate"

[postgres]
version = "19"
```

After that, `goshen deploy` ships each new version. Visitors keep using the old one until the new one responds, and if the new one fails, they never see it. The exception is an app that uses SQLite or keeps files on the server, which goes offline for a few seconds during the switch so that two versions never write to the same files at once.

## Get started

You need:

- A fresh server running Ubuntu 24.04 or 26.04 that you can connect to with SSH, as root or as a user with passwordless `sudo`
- A domain or subdomain, if your app has a website
- An app with a Dockerfile, in a Git repo

Install Goshen on your Mac or Linux computer with npm:

```bash
npm install --global goshen
```

Or with [Rust](https://rustup.rs), run `cargo install goshen`. On Windows, use it inside WSL.

Then run these in your app's repo:

```bash
goshen init     # asks a few questions, writes goshen.toml and sets up the server
goshen deploy   # builds the app on the server and puts it online
```

The first deploy tells you which DNS record to add. HTTPS starts working once the domain points to your server.

To try Goshen before you have a domain, use a name from [sslip.io](https://sslip.io), a free service that points it at the address inside it. For a server at `203.0.113.10`, that's `my-app.203-0-113-10.sslip.io`, and there's no DNS record to add.

To put another app on the same server, do the same in its repo. If one repo holds several apps, run the commands in each app's folder. Each has its own `goshen.toml`, Dockerfile and `.env.production`.

An app that uses code shared across the repo has to build from the top of it. For an app in `apps/shop`, set that in its `goshen.toml`:

```toml
[web]
domain = "myapp.com"
context = "../.."
```

The paths in its Dockerfile then start at the top of the repo.

### Update Goshen

Install the new version the same way. If it comes with a newer version of [Caddy](https://caddyserver.com), the web proxy in front of your apps, your next `goshen deploy` updates the server too. That interrupts every site on the server for a moment, and a deploy from GitHub never does it. `goshen status` says when an update is waiting.

### See what the app is doing

```bash
goshen logs             # the latest output from the website and workers
goshen logs emails      # one worker, or web, or a database such as postgres
goshen logs --follow    # keep showing new output
```

Each deploy starts new logs. Outside the app's folder, name the app, as in `goshen logs --app my-app`.

### See what the server is using

```bash
goshen status
```

This shows how much of the server's CPU, memory and disk is in use, then what each app's website, workers, databases and storage take up, and when it was last backed up. It covers everything on the server, including apps from other repos, data no app uses anymore and containers Goshen didn't start.

In an app's folder, it shows that app's server. Anywhere else, it shows every server you've used from this computer. Goshen lists those in `~/.config/goshen/servers` when you run `init`, `deploy` or `status`, and `goshen logs --app` looks for the app on them. To add one from another computer, run `goshen status --server 203.0.113.10`. If you stop using a server, remove its line.

### Deploy from GitHub

```bash
goshen connect
```

This gives the repo a key that can only deploy this app, and writes a GitHub Actions workflow. Once you push the workflow, every push to your main branch deploys the app. [Deploying from GitHub](docs/github.md) has the details.

### Delete an app

```bash
goshen delete
```

This takes the app off the server. If it has databases or storage, Goshen asks whether to keep the data or delete it. If you keep it, `goshen deploy` brings the app back with its data. In a script, use `goshen delete --keep-data`. Only a person can delete the data, by typing the app's name in a terminal. A piped answer is refused.

Goshen removes the app's containers and network, the images no other app uses, its HTTPS certificates, its deploy key and its nightly backup. Some things are outside the server, so it ends with a list of what's left for you to remove:

- The DNS records for its domains
- Any login rules or other settings in front of the site, such as in Cloudflare
- The copies in its folder of the backup bucket. Goshen never deletes a copy, and the bucket's lock and lifecycle rules may cover that folder too
- Its workflow in `.github/workflows`, and the repo's secret on GitHub that starts with `GOSHEN_DEPLOY_KEY`

### With a coding agent

Every question `init` asks has a flag, so an agent can run it too. `--yes` lets it set up the server without asking you.

```bash
goshen init --name my-app --domain myapp.com --server 203.0.113.10 --database postgres --yes
```

### Run workers

A worker runs in the background beside your website, for jobs such as sending email. Give each one a name and a command:

```toml
[workers]
emails = "npm run worker:emails"
reports = "npm run worker:reports"
```

Workers run the same build as the website, with the same variables, databases and storage, and go live with it. If one stops right after it starts, the old version stays up. When a deploy replaces a worker, it's sent `SIGTERM` and has 10 seconds to finish. The old and new workers overlap for a few seconds, unless the app uses SQLite or storage.

An app with only workers, such as a chat bot, can leave out `[web]`.

### Run a published image

To run software someone else publishes, name its image. You don't need a Dockerfile or a Git repo:

```toml
name = "uptime"
server = "203.0.113.10"

[web]
domain = "uptime.myapp.com"
image = "louislam/uptime-kuma:2"
storage = "/app/data"
```

To update it, change the version and deploy again. Goshen runs one image per app, so software that needs several, such as PostHog, won't fit.

## Settings

| Setting | What it does |
|---|---|
| `name` | Names the app on the server. Each app needs its own. |
| `server` | The server's address, such as `203.0.113.10` or `ubuntu@203.0.113.10`. A host from your SSH config works too. |
| `web.domain` | The website's domain or subdomain. Required under `[web]`. |
| `web.redirects` | Other domains that should redirect to it, such as `["www.myapp.com"]`. |
| `web.image` | A published image to run, instead of building the app. |
| `web.storage` | A folder in the container that keeps its files between deploys, such as `"/app/uploads"`. |
| `web.context` | The folder to build from, when the app needs files from outside its own, such as `"../.."`. |
| `web.port` | The port your app listens on. The default is the one your Dockerfile exposes, or 3000. |
| `web.migrate` | A command to run before each new version goes live, such as a database migration. If it fails, the old version stays up. |
| `web.build` | Values the Dockerfile takes as `ARG`s. |
| `workers` | The name and command of each worker. |
| `backups.bucket` | Where to send nightly backups. |
| `backups.recipient` | An [age](https://age-encryption.org) public key to encrypt backups with. |

The first line of the `goshen.toml` that `goshen init` writes names its schema. With it, an editor that supports TOML schemas, such as VS Code with the Even Better TOML extension, suggests settings and marks mistakes as you type. If your file doesn't have the line, add it at the top:

```toml
#:schema https://raw.githubusercontent.com/zhamann/goshen/main/goshen.schema.json
```

Your app should listen on `0.0.0.0`. The port is also in the `PORT` environment variable.

## Environment variables

Put your app's production variables in `.env.production` and add that file to `.gitignore`. Goshen gives them to the app when it runs, and never to the build. The server remembers them, so a deploy without the file keeps the last ones.

A deploy with the file replaces them all, and asks first if one would be removed. If you no longer have the file, this writes it again from the server:

```bash
goshen variables
```

Some frameworks need public values while they build, such as the ones Next.js puts in the browser. Put those in `goshen.toml`, and declare each one in the Dockerfile with `ARG`:

```toml
[web.build]
NEXT_PUBLIC_SITE_URL = "https://myapp.com"
```

They're saved in Git and in the app's image, so never put a secret there.

## Databases

Add a section to `goshen.toml`, and the next deploy starts the database and gives your app its URL:

| Section | Your app gets |
|---|---|
| `[postgres]` with `version = "19"` | `DATABASE_URL` |
| `[mysql]` with `version = "9.7"` | `DATABASE_URL` |
| `[sqlite]` | `DATABASE_URL`, a file in `/data` |
| `[redis]` with `version = "8"` | `REDIS_URL` |

Apps that use SQLite go offline for a few seconds during a deploy, so that two versions never write to the file at once.

### More than one

A second database of the same kind needs a name, which goes in front of its variable:

```toml
[postgres]
version = "19"

[postgres.reports]
version = "19"
```

The app gets `DATABASE_URL` and `REPORTS_DATABASE_URL`. A SQL database of another kind needs a name too, because both would set `DATABASE_URL`. SQLite can't have one.

### Share a database

An app can use another app's Postgres, MySQL or Redis on the same server. Say which app it's from, instead of a version:

```toml
[postgres]
from = "shop"
```

The app gets the same `DATABASE_URL` as if the database were its own. It can read and change everything in it, but it can't reach the other app. Only an app's unnamed database can be shared, and Goshen won't remove it while another app uses it. If the app deploys from GitHub, run the first deploy with a new `from` on your computer, because its key can't give it access.

### Remove a database or change its version

[Managing databases and storage](docs/databases.md) has the steps.

### A database on its own

A database doesn't need an app. Put a `goshen.toml` with only a database in any folder, and run `goshen deploy` there:

```toml
name = "analytics"
server = "203.0.113.10"

[postgres]
version = "19"
```

Apps on the server can then use it with `from = "analytics"`. `goshen init` writes this file if you answer `none` for the domain. Nothing outside the server can reach it.

## Storage

Files your app saves are lost on the next deploy, unless they're in the folder that `web.storage` names, or in `/data` if you use SQLite. Like apps that use SQLite, an app with storage goes offline for a few seconds during a deploy. To avoid that, keep uploads in a service such as Amazon S3 or Cloudflare R2.

## Backups

Goshen can copy your databases and storage to Cloudflare R2, Amazon S3, Backblaze B2 or similar every night. It's off until you name a bucket in `goshen.toml`:

```toml
[backups]
bucket = "https://s3.us-east-1.amazonaws.com/my-backups"
```

Put the bucket's key in `.env.backups`, add that file to `.gitignore` and deploy.

```bash
goshen backup                   # make a backup now
goshen restore                  # choose a backup and put its data back
goshen restore latest --test    # check that a backup works, without changing anything
```

[Backups](docs/backups.md) covers keys, encryption, deleting old copies and moving to a new server.

## Author

Built by [Zac Hamann](https://zhamann.com), with a [write-up](https://zhamann.com/projects/goshen/) of how it's built. Zac also makes [jethro](https://github.com/zhamann/jethro), which is cron for AI agents, [jericho](https://github.com/zhamann/jericho), which is a Mac menu bar to-do list that coding agents fill in, [yehi](https://github.com/zhamann/yehi), which renders video from JSON on the GPU, [beka](https://github.com/zhamann/beka), which keeps household finances for an AI agent, and [manna](https://github.com/zhamann/manna), a self-hosted recipe app.

## License

[AGPL-3.0-or-later](LICENSE). The license covers Goshen itself, not the apps you deploy with it.
