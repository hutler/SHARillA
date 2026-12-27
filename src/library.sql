-- Only migrate old pages once. A missing location on later starts must never publish a page.
BEGIN IMMEDIATE;
CREATE TABLE IF NOT EXISTS spaces (
    id TEXT PRIMARY KEY, title TEXT NOT NULL UNIQUE,
    manager TEXT REFERENCES accounts(login),
    policy TEXT NOT NULL CHECK(json_valid(policy)),
    stamp TEXT NOT NULL, archived INTEGER NOT NULL DEFAULT 0
);
INSERT INTO spaces(id,title,policy,stamp)
SELECT 'main','Общее','{"groups":null,"psina":true}',lower(hex(randomblob(16)))
WHERE NOT EXISTS (SELECT 1 FROM spaces WHERE id='main');
CREATE TABLE IF NOT EXISTS locations (
    id TEXT PRIMARY KEY, space TEXT NOT NULL REFERENCES spaces(id),
    parent TEXT, policy TEXT CHECK(policy IS NULL OR json_valid(policy)),
    archived INTEGER NOT NULL DEFAULT 0,
    UNIQUE (id,space), CHECK(parent IS NULL OR parent<>id),
    FOREIGN KEY(parent,space) REFERENCES locations(id,space) DEFERRABLE INITIALLY DEFERRED
);
CREATE INDEX IF NOT EXISTS location_children ON locations(space,parent);
INSERT INTO locations(id,space)
SELECT DISTINCT id,'main' FROM pages p WHERE (SELECT user_version FROM pragma_user_version) < 3
AND NOT EXISTS (SELECT 1 FROM locations l WHERE l.id=p.id);
PRAGMA user_version=3;
COMMIT;
