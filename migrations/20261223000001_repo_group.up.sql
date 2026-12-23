-- Named groups of repositories. A group belongs to the user who made it, but
-- the repositories in it can belong to anyone. Only new tables, so existing
-- rows are not touched.
CREATE TABLE repo_group (
    id           INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    owner_id     INTEGER NOT NULL,
    name         TEXT NOT NULL,
    description  TEXT NOT NULL DEFAULT '',
    visibility   TEXT NOT NULL DEFAULT 'public'
        CHECK (visibility IN ('public', 'private')),
    created_at   TIMESTAMP NOT NULL,
    CONSTRAINT fk_repo_group_owner FOREIGN KEY (owner_id)
        REFERENCES "user" (id) ON DELETE CASCADE
);

-- Like repositories: unique per owner, ignoring case.
CREATE UNIQUE INDEX repo_group_owner_name_unique ON repo_group (owner_id, name COLLATE NOCASE);

CREATE TABLE repo_group_member (
    group_id  INTEGER NOT NULL,
    repo_id   INTEGER NOT NULL,
    added_at  TIMESTAMP NOT NULL,
    PRIMARY KEY (group_id, repo_id),
    CONSTRAINT fk_repo_group_member_group FOREIGN KEY (group_id)
        REFERENCES repo_group (id) ON DELETE CASCADE,
    CONSTRAINT fk_repo_group_member_repo FOREIGN KEY (repo_id)
        REFERENCES repo (id) ON DELETE CASCADE
);

CREATE INDEX repo_group_member_repo_id ON repo_group_member (repo_id);
