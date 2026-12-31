# Backups

Goshen can copy your databases and storage to a bucket every night. It works with Cloudflare R2, Amazon S3, Backblaze B2 and other storage that speaks S3.

## Turn them on

1. Make a private bucket, and a key that can read and write objects in that bucket only.

2. Add the bucket to `goshen.toml`, as the service's address followed by the bucket's name:

   ```toml
   [backups]
   bucket = "https://s3.us-east-1.amazonaws.com/my-backups"
   ```

   | Service | Address |
   |---|---|
   | Cloudflare R2 | `https://<account id>.r2.cloudflarestorage.com/my-backups` |
   | Amazon S3 | `https://s3.<region>.amazonaws.com/my-backups` |
   | Backblaze B2 | `https://s3.<region>.backblazeb2.com/my-backups` |

3. Put the key in `.env.backups`, and check that `.gitignore` covers that file. Backblaze calls these `keyID` and `applicationKey`.

   ```
   ACCESS_KEY_ID=...
   SECRET_ACCESS_KEY=...
   ```

4. Run `goshen deploy` from your computer. It makes the first backup straight away, so you know it works.

The server remembers the key, and your app never sees it. To change the bucket or the key later, edit the files and run `goshen backup` or `goshen deploy`. A key from `goshen connect` can't change backups.

To turn backups off, delete the section and deploy. The copies you have stay in the bucket.

## What gets backed up

Backups run once a night, between 3:00 and 4:00 in the server's time zone, which is usually UTC. If the server is off then, the backup runs when it's back. To make one now, run `goshen backup`.

Each backup is one file, such as `my-app/2026-01-31T03-15-00Z.tar`. It has the app's Postgres, MySQL and SQLite databases and its `storage`. The app stays online, and Goshen checks each database's copy before sending it. SQLite databases inside `storage` are copied safely too.

It leaves out:

- Redis
- A database the app uses from another app. Turn on backups in the app that owns it.
- The app's environment variables. Keep a copy of `.env.production` somewhere safe. `goshen variables` gets it from the server.
- Users and permissions you added to a database yourself

`goshen status` shows when each app was last backed up, and whether the last try failed. If a nightly backup fails, the next deploy from GitHub tells you, and the next one from your computer tries it again. `goshen backup` tries it straight away and shows what's wrong.

## Delete old copies

Goshen never deletes a copy. Set a lifecycle rule on the bucket that deletes files after, say, 30 days. If the service can lock files against deletion, such as with R2's bucket locks or S3's Object Lock, lock them for slightly less time than that. The server's key can usually delete files, so a lock is what protects your copies if someone breaks into the server.

## Restore

```bash
goshen restore
```

This lists the backups and asks which one to use. It checks that the backup loads, then takes the app offline, replaces its data and starts it again. If the backup doesn't load, nothing changes. Only a person can confirm that, by typing the app's name in a terminal. A piped answer is refused.

To check that a backup works without touching the app or its data, use `--test`. A script can run this one:

```bash
goshen restore latest --test
```

### On a new server

Put the new address in `goshen.toml`. With `.env.production` and `.env.backups` in the app's folder, run `goshen init`, `goshen deploy` and then `goshen restore`. The deploy backs up the new, empty database, so **choose an earlier backup, not the latest**.

## Encrypt the copies

The storage service can read your backups unless you encrypt them. With [age](https://age-encryption.org), only you can open them, and the server can't open them either:

1. Install age and run `age-keygen -o my-backups.key`. From age 1.4, the key also resists quantum computers. For that in 1.3, add `-pq`.
2. Add the public key it prints to `goshen.toml`:

   ```toml
   [backups]
   bucket = "https://s3.us-east-1.amazonaws.com/my-backups"
   recipient = "age1..."
   ```

3. Run `goshen backup`.

**Keep the key file somewhere safe that isn't the server. Without it, nobody can open the backups.** To restore, pass it to Goshen, which uses it on your computer and never sends it anywhere. The computer needs a version of age at least as new as the one that made the key.

```bash
goshen restore --identity my-backups.key
```

## Open a copy yourself

You don't need Goshen to read a backup. Download it, and decrypt it with `age --decrypt --identity my-backups.key` if it ends in `.age`. Inside the `.tar`, `postgres.dump` opens with `pg_restore`, `mysql.sql.gz` is SQL, and `sqlite.tar.gz` and `storage.tar.gz` are folders.
