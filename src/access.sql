-- Additive migration. Existing M01 page rows and revision numbers remain untouched.
PRAGMA foreign_keys = ON;
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS accounts (
    login TEXT PRIMARY KEY, digest TEXT NOT NULL,
    kind TEXT NOT NULL CHECK(kind IN ('member','operator')),
    enabled INTEGER NOT NULL DEFAULT 1,
    generation INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS teams (
    name TEXT PRIMARY KEY,
    permission TEXT NOT NULL CHECK(permission IN ('reader','editor'))
);
CREATE TABLE IF NOT EXISTS memberships (
    login TEXT NOT NULL REFERENCES accounts(login),
    team TEXT NOT NULL REFERENCES teams(name),
    PRIMARY KEY (login,team)
);
CREATE TABLE IF NOT EXISTS grants (
    login TEXT NOT NULL REFERENCES accounts(login),
    page TEXT NOT NULL, revision INTEGER NOT NULL, until INTEGER NOT NULL,
    PRIMARY KEY (login,page),
    FOREIGN KEY(page,revision) REFERENCES pages(id,revision)
);
CREATE TABLE IF NOT EXISTS audit (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL DEFAULT (unixepoch()),
    actor TEXT NOT NULL, action TEXT NOT NULL, target TEXT NOT NULL,
    detail TEXT NOT NULL
);
-- Local sessions are scoped to one server lifetime.
CREATE TEMP TABLE sessions (
    fingerprint BLOB PRIMARY KEY, login TEXT NOT NULL,
    generation INTEGER NOT NULL, until INTEGER NOT NULL
);
CREATE TEMP TABLE login_attempts (
    login TEXT NOT NULL, at INTEGER NOT NULL DEFAULT (unixepoch())
);
COMMIT;
