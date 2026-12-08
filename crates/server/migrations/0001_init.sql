CREATE TABLE users (
  id            INTEGER PRIMARY KEY,
  email         TEXT NOT NULL UNIQUE COLLATE NOCASE,
  name          TEXT NOT NULL,
  password_hash TEXT,                       -- NULL until the invite is accepted
  is_admin      INTEGER NOT NULL DEFAULT 0,
  time_zone     TEXT NOT NULL DEFAULT 'UTC',
  created_at    INTEGER NOT NULL,
  disabled_at   INTEGER
);

CREATE TABLE sessions (
  token_hash BLOB PRIMARY KEY,              -- SHA-256 of the cookie value
  user_id    INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
) WITHOUT ROWID;

CREATE TABLE user_tokens (                  -- personal API tokens, invite and reset links
  id           INTEGER PRIMARY KEY,
  user_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  purpose      TEXT NOT NULL CHECK (purpose IN ('api', 'invite', 'reset')),
  name         TEXT,
  token_hash   BLOB NOT NULL UNIQUE,
  created_at   INTEGER NOT NULL,
  expires_at   INTEGER,
  last_used_at INTEGER
);

CREATE TABLE environments (
  id   INTEGER PRIMARY KEY,
  name TEXT NOT NULL UNIQUE
);

CREATE TABLE hosts (
  id                  INTEGER PRIMARY KEY,
  name                TEXT NOT NULL UNIQUE,
  access              TEXT NOT NULL CHECK (access IN ('owned', 'public')),
  token_hash          BLOB UNIQUE,          -- NULL = revoked
  environment_id      INTEGER REFERENCES environments(id),
  created_by          INTEGER REFERENCES users(id) ON DELETE SET NULL,
  created_at          INTEGER NOT NULL,
  last_report_at      INTEGER,              -- server receive time
  report_generated_at INTEGER,              -- agent time, for ordering
  hostname TEXT, arch TEXT, os_id TEXT, os_version TEXT, os_name TEXT,
  kernel_running TEXT, kernel_latest TEXT, reboot_required INTEGER,
  agent_version TEXT, report_format INTEGER,
  errors TEXT                               -- JSON: collector-level errors of the last report
);

CREATE TABLE host_owners (
  host_id INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
  user_id INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  PRIMARY KEY (host_id, user_id)
) WITHOUT ROWID;
CREATE INDEX host_owners_user ON host_owners(user_id);

CREATE TABLE sources (
  id            INTEGER PRIMARY KEY,
  host_id       INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
  kind          TEXT NOT NULL CHECK (kind IN ('system', 'app', 'container')),
  ecosystem     TEXT NOT NULL,
  container     TEXT NOT NULL DEFAULT '',
  location      TEXT NOT NULL,
  app           TEXT,                       -- app directory for display/grouping
  read_from     TEXT NOT NULL,
  channel       TEXT,                       -- JSON from the report
  container_image TEXT,
  error         TEXT,
  first_seen_at INTEGER NOT NULL,
  last_seen_at  INTEGER NOT NULL,
  UNIQUE (host_id, kind, ecosystem, container, location)
);

CREATE TABLE packages (
  id        INTEGER PRIMARY KEY,
  ecosystem TEXT NOT NULL,
  name      TEXT NOT NULL,
  UNIQUE (ecosystem, name)
);

CREATE TABLE upstream (
  package_id    INTEGER PRIMARY KEY REFERENCES packages(id) ON DELETE CASCADE,
  status        TEXT NOT NULL CHECK (status IN ('ok', 'not_found', 'error')),
  error         TEXT,
  releases      TEXT,                       -- JSON [[version, released_at|null, flags], …] ascending
  latest_tag    TEXT,
  deprecated    TEXT,
  etag          TEXT,
  ok_at         INTEGER,                    -- last successful answer (L8 "age")
  checked_at    INTEGER NOT NULL,
  next_check_at INTEGER NOT NULL,
  failures      INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX upstream_due ON upstream(next_check_at);

CREATE TABLE repo_indexes (
  id         INTEGER PRIMARY KEY,
  ecosystem  TEXT NOT NULL,
  url        TEXT NOT NULL UNIQUE,
  status     TEXT NOT NULL CHECK (status IN ('ok', 'not_found', 'error')),
  error      TEXT,
  etag       TEXT,
  fetched_at INTEGER,
  next_check_at INTEGER NOT NULL,
  failures   INTEGER NOT NULL DEFAULT 0
);
-- Only the packages some source asked about are kept. A NULL version records that the index
-- was searched for the name and does not list it, so a new name is the only reason to refetch.
CREATE TABLE repo_index_entries (
  index_id INTEGER NOT NULL REFERENCES repo_indexes(id) ON DELETE CASCADE,
  name     TEXT NOT NULL,
  version  TEXT,
  PRIMARY KEY (index_id, name)
) WITHOUT ROWID;

CREATE TABLE rules (
  id             INTEGER PRIMARY KEY,
  kind           TEXT NOT NULL CHECK (kind IN ('ignore', 'pin', 'snooze')),
  ecosystem      TEXT NOT NULL,
  package        TEXT NOT NULL,             -- normalized name
  scope          TEXT NOT NULL CHECK (scope IN ('owned', 'environment', 'host', 'source')),
  environment_id INTEGER REFERENCES environments(id) ON DELETE CASCADE,
  host_id        INTEGER REFERENCES hosts(id) ON DELETE CASCADE,
  source_id      INTEGER REFERENCES sources(id) ON DELETE CASCADE,
  classes        TEXT,                      -- ignore: JSON array, NULL = all
  range          TEXT,                      -- pin
  allow_prerelease INTEGER NOT NULL DEFAULT 0,
  until          INTEGER,                   -- snooze
  until_latest   TEXT,                      -- snooze
  reason         TEXT,
  author_id      INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  created_at     INTEGER NOT NULL
);
CREATE INDEX rules_package ON rules(ecosystem, package);

CREATE TABLE installed (
  id              INTEGER PRIMARY KEY,
  source_id       INTEGER NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
  package_id      INTEGER NOT NULL REFERENCES packages(id),
  version         TEXT NOT NULL,
  candidate       TEXT,
  repo            TEXT,
  direct          INTEGER,                  -- NULL = not applicable
  first_seen_at   INTEGER NOT NULL,
  -- derived by drift::recompute
  latest          TEXT,
  latest_in_major TEXT,
  releases_behind INTEGER,
  drift           TEXT NOT NULL DEFAULT 'unknown'
                  CHECK (drift IN ('current', 'patch', 'minor', 'major', 'unknown')),
  behind_since    INTEGER,
  rule_id         INTEGER REFERENCES rules(id) ON DELETE SET NULL,
  effect          TEXT CHECK (effect IN ('ignore', 'pin', 'snooze')),
  counted         INTEGER NOT NULL DEFAULT 0,
  UNIQUE (source_id, package_id, version)
);
CREATE INDEX installed_package ON installed(package_id);

CREATE TABLE changes (
  id           INTEGER PRIMARY KEY,
  host_id      INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
  at           INTEGER NOT NULL,
  source_label TEXT NOT NULL,               -- survives source deletion
  ecosystem    TEXT NOT NULL,
  package_id   INTEGER REFERENCES packages(id),
  kind         TEXT NOT NULL CHECK (kind IN
               ('added', 'removed', 'upgraded', 'downgraded', 'source_added', 'source_removed')),
  from_version TEXT,
  to_version   TEXT
);
CREATE INDEX changes_host_at ON changes(host_id, at);
CREATE INDEX changes_package_at ON changes(package_id, at);
CREATE INDEX changes_at ON changes(at);

CREATE TABLE alert_rules (
  id            INTEGER PRIMARY KEY,
  user_id       INTEGER NOT NULL REFERENCES users(id) ON DELETE CASCADE,
  name          TEXT NOT NULL,
  hosts         TEXT NOT NULL CHECK (hosts IN ('visible', 'mine', 'chosen')),
  ecosystems    TEXT,                       -- JSON array, NULL = all
  packages      TEXT,                       -- JSON array of "ecosystem:name", NULL = all
  min_drift     TEXT NOT NULL CHECK (min_drift IN ('patch', 'minor', 'major')),
  include_stale INTEGER NOT NULL,
  timing        TEXT NOT NULL CHECK (timing IN ('immediate', 'daily', 'weekly')),
  layout        TEXT NOT NULL CHECK (layout IN ('host', 'package')),
  muted_until   INTEGER,
  next_send_at  INTEGER,
  created_at    INTEGER NOT NULL,
  updated_at    INTEGER NOT NULL
);
CREATE TABLE alert_rule_targets (
  rule_id        INTEGER NOT NULL REFERENCES alert_rules(id) ON DELETE CASCADE,
  host_id        INTEGER REFERENCES hosts(id) ON DELETE CASCADE,
  environment_id INTEGER REFERENCES environments(id) ON DELETE CASCADE,
  CHECK ((host_id IS NULL) <> (environment_id IS NULL))
);
CREATE TABLE alert_items (
  rule_id    INTEGER NOT NULL REFERENCES alert_rules(id) ON DELETE CASCADE,
  gap_key    TEXT NOT NULL,                 -- "d:<source>:<package>:<version>:<class>" | "s:<host>:<last_report_at>"
  host_id    INTEGER NOT NULL REFERENCES hosts(id) ON DELETE CASCADE,
  installed_id INTEGER REFERENCES installed(id) ON DELETE SET NULL,
  matched_at INTEGER NOT NULL,
  sent_at    INTEGER,
  suppressed INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (rule_id, gap_key)
) WITHOUT ROWID;
CREATE INDEX alert_items_unsent ON alert_items(rule_id) WHERE sent_at IS NULL AND suppressed = 0;

CREATE TABLE outbox (
  id              INTEGER PRIMARY KEY,
  channel         TEXT NOT NULL,
  recipient       TEXT NOT NULL,
  subject         TEXT NOT NULL,
  body_text       TEXT NOT NULL,
  body_html       TEXT,
  created_at      INTEGER NOT NULL,
  attempts        INTEGER NOT NULL DEFAULT 0,
  next_attempt_at INTEGER NOT NULL,
  sent_at         INTEGER,
  error           TEXT
);

CREATE TABLE server_state (
  key   TEXT PRIMARY KEY,
  value TEXT NOT NULL                       -- JSON: job status, etc.
) WITHOUT ROWID;
