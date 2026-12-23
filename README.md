# Goshen

Put the app in a Git repo live on a server you own. One small file in the repo says what the app needs, and one command ships it.

```toml
name = "my-app"
server = "203.0.113.10"

[web]
domain = "myapp.com"
migrate = "npm run migrate"

[postgres]
version = "19"
```

It runs any web app with a Dockerfile, and Postgres, MySQL, SQLite or Redis beside it.

## What you need

- **A fresh server** running Ubuntu 24.04 or 26.04, which you can reach over SSH as root or as a user with passwordless `sudo`. Goshen needs ports 80 and 443 to itself, so a server that already runs a web server won't work.
- **A domain** you can add a DNS record to.
- **A Git repo with a Dockerfile.** You don't need Docker on your computer, because the server builds the app.

## Start

```bash
goshen init
```

`init` asks for the app's name, domain, server and databases, and writes `goshen.toml`. Then it connects to the server and, once you agree, installs Docker and starts a web proxy. If the repo already has a `goshen.toml`, it goes straight to the server, which is how you move to a new one.

Coding agents and scripts can pass the answers instead. `--yes` agrees to the server setup, so an agent should ask the server's owner first:

```bash
goshen init --name my-app --domain myapp.com --server 203.0.113.10 --database postgres --yes
```

Then ship it:

```bash
goshen deploy
```

`deploy` sends the files Git would commit, builds them on the server and starts the new version. Visitors move to it only after it answers, so a deploy that fails leaves the old version up. HTTPS is automatic once the domain points to the server.

You can deploy as many apps to one server as it has room for. Run `init` and `deploy` in each repo.

## Settings

| Setting | Meaning |
|---|---|
| `name` | The app's name on the server. No two apps can share one. |
| `server` | Where to deploy: `203.0.113.10`, `ubuntu@203.0.113.10` or a host from your SSH config. The user is `root` unless you give one. |
| `web.domain` | The domain the app is served at. |
| `web.redirects` | Other domains that send visitors to `web.domain`, keeping the rest of the address, such as `["www.myapp.com"]`. |
| `web.port` | The port the app listens on. Leave it out to use the one the Dockerfile exposes, or 3000 if it exposes none. |
| `web.migrate` | A command that updates the database's tables, such as `npm run migrate`. It runs in the new version's container before visitors move to it. If it fails, the old version stays up. |

The app gets that port in `PORT`. It has to listen on `0.0.0.0`, not `localhost`.

## Secrets

Put them in `.env.production`, which Git has to ignore. Goshen sends the variables to the running app and keeps them out of the build. Each deploy replaces them all.

## Databases

Add a section for each database the app needs, and the next deploy starts it and connects the app:

| Section | The app gets | |
|---|---|---|
| `[postgres]` | `DATABASE_URL` | Set `version`, such as `"19"` |
| `[mysql]` | `DATABASE_URL` | Set `version` with two numbers, such as `"9.7"` |
| `[sqlite]` | `DATABASE_URL`, which is `file:/data/app.db` | Has no settings. Everything in `/data` is kept between deploys. |
| `[redis]` | `REDIS_URL` | Set `version`, such as `"8"` |

An app can have Redis and one of the others. Only the app can reach its databases, and Goshen makes up their passwords.

With SQLite, the old version stops before the new one starts, so the two never write at once. The site is down for those few seconds.

**Goshen doesn't back up your data.** Losing the server means losing its databases, so set up backups if the data matters. These run on the server as root, and print a copy you can save somewhere else:

```bash
docker exec goshen-my-app-postgres pg_dump --username app app
docker exec goshen-my-app-mysql sh -c 'mysqldump --user=root --password="$MYSQL_ROOT_PASSWORD" --single-transaction app'
```

### Remove a database

Take its section out of `goshen.toml` and deploy. Goshen asks whether to keep the data or delete it. Kept data stays on the server, and putting the section back reconnects it. With nobody there to answer, the deploy stops. `goshen deploy --keep-data` keeps the data without asking, and only a person can choose to delete it.

## Change a database's version

A newer release of the same version, such as Postgres `19.1` to `19.2`, needs only the new number in `goshen.toml` and a deploy. A new major version can't read the old one's data, so Goshen stops instead of trying. The data has to be copied, and the site is down while you do it.

### Postgres

On the server, as root, stop the app, save its data and remove the old Postgres. The old version's data stays on the server.

```bash
docker stop $(docker ps --quiet --filter label=goshen.app=my-app --filter label=goshen.role=web) &&
  docker exec goshen-my-app-postgres pg_dump --username app --clean --if-exists app > /root/my-app.sql &&
  docker stop goshen-my-app-postgres &&
  docker rm goshen-my-app-postgres
```

Change `version` in `goshen.toml` and run `goshen deploy`. The app starts with an empty database. Then load the data on the server:

```bash
docker exec --interactive goshen-my-app-postgres psql --username app --quiet --set ON_ERROR_STOP=1 app < /root/my-app.sql &&
  docker restart $(docker ps --quiet --filter label=goshen.app=my-app --filter label=goshen.role=web)
```

To go back, remove the new Postgres with the same last two commands, put the old version back in `goshen.toml` and deploy.

## What it doesn't do

- **Set up a firewall.** Only the proxy listens on the internet, but the server's other settings are up to you.
- **Keep other files between deploys.** Anything an app writes outside its databases, or outside `/data` with SQLite, is lost when the next version replaces it.
- **Remove apps.** Do that over SSH with Docker.

## Contributing

Bug reports and ideas are welcome. Code isn't yet: see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[AGPL-3.0 or later](LICENSE). It covers Goshen, not the apps you deploy with it, so they can stay private. If you offer a changed version of Goshen to others, including over a network, you have to share its source with them.
