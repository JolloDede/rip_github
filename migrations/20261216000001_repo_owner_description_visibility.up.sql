-- Repositories created through the web UI or API belong to a user and carry a
-- description and a visibility.
--
-- owner_id is nullable only because SQLite cannot add a NOT NULL foreign key
-- column to a table that may already hold rows. Every repository created from
-- now on has an owner; rows from before this migration keep NULL.
ALTER TABLE repo ADD COLUMN owner_id INTEGER
    REFERENCES "user" (id) ON DELETE CASCADE;
ALTER TABLE repo ADD COLUMN description TEXT NOT NULL DEFAULT '';
ALTER TABLE repo ADD COLUMN visibility TEXT NOT NULL DEFAULT 'public'
    CHECK (visibility IN ('public', 'private'));

-- A user cannot have two repositories whose names differ only in case, and
-- two rows never point at the same bare repository on disk.
CREATE UNIQUE INDEX IF NOT EXISTS repo_owner_name_unique ON repo (owner_id, name COLLATE NOCASE);
CREATE UNIQUE INDEX IF NOT EXISTS repo_path_unique ON repo (path);
CREATE INDEX IF NOT EXISTS repo_owner_id ON repo (owner_id);
