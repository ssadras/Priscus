# Priscus — Operations

How to install, configure, upgrade, back up, restore and troubleshoot a Priscus server. Every command here exists in the release; run them as written, replacing only the values in `<angle brackets>`.

All server state is one SQLite database (`/var/lib/priscus/priscus.db`) and one configuration directory (`/etc/priscus/`). Back those two up and you can rebuild the server.

Paths used below:

| Path | What |
| --- | --- |
| `/usr/local/bin/priscus-server` | the binary |
| `/usr/local/share/priscus/agents/` | agent binaries and `SHA256SUMS`, handed to hosts by the server |
| `/etc/priscus/server.toml` | configuration |
| `/var/lib/priscus/priscus.db` | the database (plus `priscus.db-wal` and `priscus.db-shm` while running) |
| `/etc/systemd/system/priscus-server.service` | the unit, service name `priscus-server` |

Every `priscus-server` command reads `/etc/priscus/server.toml` unless you pass `--config <file>`. Run them as the `priscus` user, as in the examples, so the files they create belong to it:

```sh
sudo -u priscus priscus-server <command>
```

## 1. Install

You need a Linux x86_64 or aarch64 machine with systemd, root access, and the release tarball for its architecture (`uname -m` prints it).

1. Unpack the tarball:

   ```sh
   tar xzf priscus-server-<version>-<arch>.tar.gz
   ```

2. Run the installer as root. Replace the email, the name and the password. The password (at least the length the server demands, and not guessable) is read from standard input, so it never appears in the process list:

   ```sh
   echo '<admin password>' | sudo ./priscus-server-<version>-<arch>/deploy/install-server.sh \
       --admin-email <you@example.com> --admin-name "<Your Name>"
   ```

   The script creates the `priscus` system user and the directories, installs the binary, the agents and the unit, writes a starter `/etc/priscus/server.toml` if there is none, applies the database schema, creates the first administrator, then enables and starts `priscus-server`.

3. Open `/etc/priscus/server.toml` and set `public_url` to the address your users and hosts will really use (for example `https://priscus.example.com`). Then restart:

   ```sh
   sudo systemctl restart priscus-server
   ```

4. Check that it runs:

   ```sh
   systemctl is-active priscus-server
   curl -fsS http://127.0.0.1:8443/healthz
   ```

   The first prints `active`, the second prints `ok`. Then log in at `public_url` with the email and password from step 2.

5. Make sure the first backup works before you rely on the server (section 6).

To enroll hosts, sign in, open Settings, then Hosts, and follow the enrollment dialog: it shows the one `curl … | sudo sh` line to run on the host. From the command line you can create a host and print its token (shown once) with:

```sh
sudo -u priscus priscus-server host add <host-name> --owner <owner@example.com>
```

Add `--public` to make the host visible to every user.

## 2. Configure

The file is TOML. Every key is optional, and an unknown key is an error, so a typo stops the server with a message instead of being ignored. Check the file and see what the server will use:

```sh
sudo -u priscus priscus-server check-config
```

The starter file, `deploy/server.example.toml` in the tarball, lists the keys. The ones you will touch:

| Key | Default | Meaning |
| --- | --- | --- |
| `listen` | `0.0.0.0:8443` | address the server listens on. Use `127.0.0.1:8443` behind a reverse proxy on the same machine |
| `public_url` | `http://localhost:8443` | the address browsers and hosts use. Must start with `http://` or `https://`. With `https://` the session cookie is marked Secure, and requests whose `Origin` differs from it are refused |
| `data_dir` | `/var/lib/priscus` | where `priscus.db` lives |
| `agents_dir` | `/usr/local/share/priscus/agents` | agent binaries served to hosts |
| `trusted_proxies` | none | addresses or networks (`"127.0.0.1"`, `"10.0.0.0/8"`) of reverse proxies whose `X-Forwarded-For` or `Forwarded` header is believed. See section 3 |
| `resolver.allow_private_repos` | `false` | let the server download from loopback, private, link-local and unique-local addresses. See section 3 |
| `health_listen` | off | a second address that serves only `/healthz`, for a monitor that must not reach the main port |
| `hosts.stale_after` | `24h` | a host that has not reported for this long is shown as stale |
| `retention.changes` | `365d` | change history older than this is deleted by the daily housekeeping |
| `resolver.interval`, `resolver.cache_ttl` | `30m`, `12h` | how often registries are asked, and how long an answer is trusted |
| `resolver.contact` | empty | a URL or address sent to registries in the User-Agent. Set it |
| `runtime.log_format` | `text` | `text` or `json` |

Durations are a whole number followed by `s`, `m`, `h` or `d`. Apply a change with `sudo systemctl restart priscus-server`.

Email (`[smtp]`) is configured in the same file; see the commented block in the starter file.

## 3. TLS and reverse proxy

The server does not terminate TLS itself yet: a `[tls]` section makes `serve` refuse to start. Put a reverse proxy in front of it. Agents send their token on every report, so serve Priscus over HTTPS everywhere except on localhost.

1. In `/etc/priscus/server.toml`:

   ```toml
   listen = "127.0.0.1:8443"
   public_url = "https://priscus.example.com"
   ```

2. Configure the proxy to forward all paths to `http://127.0.0.1:8443`, keep the `Host` header, and pass request bodies up to at least 64 MiB (reports can be large). A minimal nginx server block:

   ```nginx
   server {
       listen 443 ssl;
       server_name priscus.example.com;
       ssl_certificate     /etc/ssl/priscus/fullchain.pem;
       ssl_certificate_key /etc/ssl/priscus/privkey.pem;
       client_max_body_size 64m;

       location / {
           proxy_pass http://127.0.0.1:8443;
           proxy_set_header Host $host;
       }
   }
   ```

   Caddy needs only `priscus.example.com { reverse_proxy 127.0.0.1:8443 }`.

3. Restart Priscus and test through the proxy: `curl -fsS https://priscus.example.com/healthz` prints `ok`.

4. Tell Priscus which proxy to believe. The login throttle counts failed logins per email and per client address. By default the client address is the one the connection comes from, which behind a proxy is the proxy itself, so every user would share one counter. Name the proxy in `server.toml` and the server reads the client address from the headers the proxy sets:

   ```toml
   trusted_proxies = ["127.0.0.1"]
   ```

   The proxy must set `X-Forwarded-For` (nginx: `proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;`, Caddy does it by default) or `Forwarded`. The server reads the header from the right and takes the first address that is not itself in `trusted_proxies`, so a client that sends its own `X-Forwarded-For` cannot choose the address it is counted under. Headers from any peer that is not listed are ignored. List only proxies you run: with a wrong entry anyone who can reach that address can pick the counter their failures land on. IPv6 clients are counted per /64 network.

With `public_url` starting `https://`, the session cookie is named `__Host-priscus` and marked `Secure` whether TLS ends at the server's proxy or elsewhere, and every response carries `Strict-Transport-Security`. Browsers then refuse to open the dashboard over plain http at that name, so serve the proxy's port 80 as a redirect only.

Every response also carries a strict `Content-Security-Policy`, `X-Content-Type-Options`, `X-Frame-Options`, `Referrer-Policy` and `Permissions-Policy`; the proxy should pass them through. Limits: request bodies are capped at 64 KiB, except reports (16 MiB compressed, 64 MiB unpacked); a host may send ten reports in a burst and then one every 30 seconds; query strings are capped at 2 KiB. The server sets no timeout for clients that send their request very slowly, so let the proxy do that (nginx `client_header_timeout` and `client_body_timeout`).

### Where the server fetches from

Hosts name the package repositories in their reports, and the server downloads their indexes. So that a host token cannot be used to make the server call its own network, the server refuses addresses that are loopback, private (10/8, 172.16/12, 192.168/16, fc00::/7), link-local (169.254/16, fe80::/10), shared (100.64/10) or otherwise not public. It checks the addresses a name resolves to at connection time, addresses written into a URL, and every redirect (at most five). The refusal appears in the log and in the package's error as `... is not a public address`.

If your hosts use an internal mirror on a private address, set `allow_private_repos = true` under `[resolver]`. That lifts the check for every fetch, so use it only when all hosts that can report are trusted. A proxy named in `HTTPS_PROXY` does the name resolution itself and is trusted as your own choice.

Hosts that trust a private CA use the agent's `--ca-file` option at install time.

## 4. Upgrade

An upgrade replaces the binary and the agents and restarts the service. Pending schema migrations run at start-up, and before they run the server copies the database to `priscus.db.pre-v<N>` next to it (`N` is the schema version about to be applied). The newest three such copies are kept.

1. Back up first, to a path that does not exist yet:

   ```sh
   sudo -u priscus priscus-server backup /var/backups/priscus/priscus-$(date +%Y%m%d).db
   ```

2. Unpack the new tarball and run the installer again. Leave out the admin options; if you pass them, a user with that email that already exists is left as it is:

   ```sh
   tar xzf priscus-server-<new-version>-<arch>.tar.gz
   sudo ./priscus-server-<new-version>-<arch>/deploy/install-server.sh
   ```

   Your `server.toml` and database are kept. The script runs `priscus-server migrate`, then restarts the service.

3. Check:

   ```sh
   systemctl is-active priscus-server
   sudo -u priscus priscus-server check-db
   ```

   `check-db` prints `integrity_check: ok` and the schema version. Open the dashboard and look at the footer and `/api/v1/status` for the resolver's first run.

Agents keep working across an upgrade. There is only one report format so far; when a later release introduces another, it will also accept the previous one.

### Rolling back

If the new version misbehaves and the schema changed, the database is no longer readable by the old binary ("database is at schema version N, but this server only knows up to M"). Go back to the copy made before the migration:

```sh
sudo systemctl stop priscus-server
sudo -u priscus ls /var/lib/priscus
sudo -u priscus cp /var/lib/priscus/priscus.db.pre-v<N> /var/lib/priscus/priscus.db
sudo rm -f /var/lib/priscus/priscus.db-wal /var/lib/priscus/priscus.db-shm
```

Then install the old release with its `install-server.sh` as in step 2. Changes made after the upgrade are lost; the copy is the state just before it.

### Schema policy

`crates/server/migrations/0001_init.sql` is frozen from v1.0.0. A schema change is always a new numbered file, never an edit of an existing one, and a test fails if 0001 changes. The server refuses to start on a database newer than itself.

## 5. Housekeeping

The server runs a cleanup once a day at 03:00 UTC. Each deletion runs in small batches (500 rows per transaction), so reports and requests are never kept waiting. It removes:

- change history older than `retention.changes`;
- expired sessions, and expired invite and password-reset links;
- outbox mail older than 30 days, sent or given up;
- cached registry data (`upstream`) and packages that no host reports any more, and package-index entries that no container source needs;

and then runs `PRAGMA optimize`. A line `housekeeping finished` with the deleted counts appears in the log (`journalctl -u priscus-server`), and the result is stored under the key `housekeeping` in the `server_state` table. Current state (hosts, packages, rules, alert rules) is never deleted by it.

## 6. Backup

A backup is a consistent copy of the database, made while the server runs, plus a copy of `/etc/priscus/`.

```sh
sudo install -d -m 0700 -o priscus -g priscus /var/backups/priscus
sudo -u priscus priscus-server backup /var/backups/priscus/priscus-$(date +%Y%m%d).db
sudo tar czf /var/backups/priscus/etc-priscus-$(date +%Y%m%d).tar.gz -C / etc/priscus
```

`backup` checks the copy (`PRAGMA integrity_check`), prints the schema version, refuses to overwrite an existing file, and fails when there is no database instead of creating an empty one. The copy is readable by its owner only, because it contains password hashes and token hashes. The `/etc/priscus` archive can hold the SMTP password and TLS keys: keep it as private.

To run it every night, create `/etc/cron.d/priscus-backup`:

```
15 2 * * * priscus /usr/local/bin/priscus-server backup /var/backups/priscus/priscus-$(date +\%Y\%m\%d).db
```

and delete old copies yourself, for example `find /var/backups/priscus -name 'priscus-*.db' -mtime +14 -delete`. Copy the files off the machine.

## 7. Restore

Use this on a new or damaged server. Install the same or a newer version of Priscus first (section 1; you can skip the admin options and ignore the empty database it creates).

1. Check the backup without touching anything. This restores it into a temporary directory, checks integrity, migrates it, compares row counts and starts a server on it:

   ```sh
   sudo -u priscus PRISCUS_SERVER=/usr/local/bin/priscus-server \
       ./priscus-server-<version>-<arch>/deploy/restore-check.sh /var/backups/priscus/priscus-<date>.db
   ```

   It ends with `restore-check: passed`. The check starts a throwaway server on a random local port and sends no traffic to registries. Run it regularly on your backups too, not only when you need them.

2. Stop the server and put the files back:

   ```sh
   sudo systemctl stop priscus-server
   sudo tar xzf /var/backups/priscus/etc-priscus-<date>.tar.gz -C /
   sudo install -m 0600 -o priscus -g priscus /var/backups/priscus/priscus-<date>.db /var/lib/priscus/priscus.db
   sudo rm -f /var/lib/priscus/priscus.db-wal /var/lib/priscus/priscus.db-shm
   ```

   The last line matters: a leftover `-wal` file from the old database must not be applied to the restored one.

3. Start and check:

   ```sh
   sudo systemctl start priscus-server
   sudo -u priscus priscus-server check-db
   curl -fsS http://127.0.0.1:8443/healthz
   ```

   Log in. Hosts, rules, alert rules and history are back. Hosts report on their own schedule, and keep their tokens.

## 8. User management

Users are managed by administrators in the dashboard (Admin page: invite, disable, delete, reset password, grant admin) and by these commands, which work even when nobody can log in:

| Task | Command |
| --- | --- |
| Create a user. The password is read from one line of standard input | `echo '<password>' \| sudo -u priscus priscus-server user add <email> --name "<Name>" [--admin]` |
| List users (flags: `admin`, `disabled`, `invited`) | `sudo -u priscus priscus-server user list` |
| Print a one-hour password reset link | `sudo -u priscus priscus-server user reset <email>` |

If the only administrator has lost their password, `user reset` prints a link; open it in a browser and choose a new password. If no administrator exists, create one with `user add --admin`.

## 9. Troubleshooting

First look at the log and the health check:

```sh
sudo journalctl -u priscus-server -n 100 --no-pager
curl -fsS http://127.0.0.1:8443/healthz
```

| Symptom | Cause and fix |
| --- | --- |
| The service restarts in a loop; the log says `parsing /etc/priscus/server.toml` | A typo or unknown key. Run `sudo -u priscus priscus-server check-config`; the message names the key. |
| `built-in TLS is not available yet` | Remove `[tls]` and use a reverse proxy (section 3). |
| `listening on 0.0.0.0:8443: Address already in use` | Another program uses the port. Change `listen`. |
| `database is at schema version N, but this server only knows up to M` | The binary is older than the database. Install the newer release, or roll back as in section 4. |
| `unable to open database file` | The `priscus` user cannot write `/var/lib/priscus`. Run `sudo chown -R priscus:priscus /var/lib/priscus`. |
| Browser login fails with 403, or the page loads but actions fail | `public_url` differs from the address in the browser (scheme, host or port). Fix `public_url`. |
| Login says too many attempts | Wait for the time it names. Behind a proxy, check that `trusted_proxies` names it (section 3), or everyone is counted as one client. |
| A host shows stale | It has not reported for `hosts.stale_after`. On the host: `systemctl status priscus-agent.timer`, `journalctl -u priscus-agent -n 50`. A 401 means its token was revoked; a 409 means the host clock produced a report older than the last one. |
| A host report is rejected with 415 | The agent's report format is not one this server accepts (format 1 only). Upgrade the server or the agent. |
| Packages show unknown drift | The registry could not be reached or does not know the package. The status page lists resolver failures; check the log for `resolver cycle failed` or `package index fetch failed`, and the server's outbound access to the registries. |
| Disk usage grows | `ls -l /var/lib/priscus`. `priscus.db.pre-v*` copies (three at most) and `-wal` are normal. Lower `retention.changes` to keep less history; housekeeping removes the old rows within a day, and the file is reused. |
| You suspect a damaged database | `sudo systemctl stop priscus-server`, then `sudo -u priscus priscus-server check-db`. If it does not say `integrity_check: ok`, restore the latest backup (section 7). |
