# Managing databases and storage

In the commands below, replace `my-app` with your app's `name`. Run them on the server as root. For a named database such as `[postgres.reports]`, replace `postgres` in container and volume names with `postgres.reports`.

## Back up

[Goshen can do this every night](backups.md). To make a copy by hand instead, use these commands.

Each command prints a copy of the database. Save it somewhere other than the server.

```bash
docker exec goshen-my-app-postgres pg_dump --username app app
docker exec goshen-my-app-mysql sh -c 'mysqldump --user=root --password="$MYSQL_ROOT_PASSWORD" --single-transaction app'
docker run --rm --volume goshen-my-app-sqlite-3:/data alpine:3.25 sh -c 'apk add --quiet sqlite && sqlite3 /data/app.db .dump'
```

If your app has `storage`, this saves the folder to `/root/my-app-storage.tar.gz`. The app is offline while it runs, so nothing changes partway through.

```bash
app=$(docker ps --quiet --filter label=goshen.app=my-app --filter label=goshen.domain)
docker stop $app
docker run --rm --volume goshen-my-app-storage-1:/storage:ro alpine:3.25 tar -cz -C /storage . > /root/my-app-storage.tar.gz
docker start $app
```

## Remove a database

Delete its section from `goshen.toml`, or the `storage` line, and run `goshen deploy`. Goshen asks whether to keep the data or delete it. If you keep it, putting the section back reconnects it.

In a script, use `goshen deploy --keep-data`. Only a person can delete the data, by typing the app's name in a terminal. A piped answer is refused.

## Change the version

For a minor update, such as Postgres 19.1 to 19.2, change `version` in `goshen.toml` and deploy.

A new major version can't read the old one's data, so Goshen stops the deploy and changes nothing. You have to copy the data across yourself, and the app is offline while you do. If other apps share the database, stop them first and start them again at the end.

### Postgres

1. Stop the app, save its data and remove the old Postgres container. The old data stays on the server.

   ```bash
   docker stop $(docker ps --quiet --filter label=goshen.app=my-app --filter label=goshen.domain) &&
     docker exec goshen-my-app-postgres pg_dump --username app --clean --if-exists app > /root/my-app.sql &&
     docker stop goshen-my-app-postgres &&
     docker rm goshen-my-app-postgres
   ```

2. On your computer, change `version` in `goshen.toml` and run `goshen deploy`. The app comes back with an empty database.

3. Load the data and restart the app.

   ```bash
   docker exec --interactive goshen-my-app-postgres psql --username app --quiet --set ON_ERROR_STOP=1 app < /root/my-app.sql &&
     docker restart $(docker ps --quiet --filter label=goshen.app=my-app --filter label=goshen.domain)
   ```

To go back to the old version, remove the new Postgres container, put the old `version` back and deploy:

```bash
docker stop goshen-my-app-postgres && docker rm goshen-my-app-postgres
```
