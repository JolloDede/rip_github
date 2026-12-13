-- Initial schema, ported from the former SeaORM migration
-- m20220101_000001_create_table.

CREATE TABLE IF NOT EXISTS repo (
    id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    name        TEXT NOT NULL,
    path        TEXT NOT NULL,
    remote_url  TEXT,
    created_at  TIMESTAMP NOT NULL
);

CREATE TABLE IF NOT EXISTS "user" (
    id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    username    TEXT NOT NULL,
    e_mail      TEXT NOT NULL,
    created_at  TIMESTAMP NOT NULL,
    last_login  TIMESTAMP,
    role        TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS author (
    id       INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    user_id  INTEGER,
    e_mail   TEXT NOT NULL,
    name     TEXT NOT NULL,
    CONSTRAINT fk_author_user FOREIGN KEY (user_id)
        REFERENCES "user" (id) ON DELETE SET NULL
);

CREATE TABLE IF NOT EXISTS commit_meta (
    hash_id    TEXT PRIMARY KEY NOT NULL,
    author     TEXT NOT NULL,
    message    TEXT NOT NULL,
    timestamp  TIMESTAMP NOT NULL,
    refs       TEXT,
    repo_id    INTEGER NOT NULL,
    author_id  INTEGER,
    CONSTRAINT fk_commit_repo FOREIGN KEY (repo_id)
        REFERENCES repo (id) ON DELETE CASCADE,
    CONSTRAINT fk_commit_author FOREIGN KEY (author_id)
        REFERENCES author (id) ON DELETE SET NULL
);

CREATE TABLE IF NOT EXISTS issue (
    id           INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    title        TEXT NOT NULL,
    description  TEXT NOT NULL,
    status       TEXT NOT NULL,
    priority     TEXT NOT NULL,
    created_at   TIMESTAMP NOT NULL,
    updated_at   TIMESTAMP NOT NULL,
    assignee_id  INTEGER,
    reporter_id  INTEGER NOT NULL,
    repo_id      INTEGER NOT NULL,
    CONSTRAINT fk_issue_assignee FOREIGN KEY (assignee_id)
        REFERENCES "user" (id) ON DELETE SET NULL,
    CONSTRAINT fk_issue_reporter FOREIGN KEY (reporter_id)
        REFERENCES "user" (id) ON DELETE CASCADE,
    CONSTRAINT fk_issue_repo FOREIGN KEY (repo_id)
        REFERENCES repo (id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS branch (
    id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    repo_id     INTEGER NOT NULL,
    name        TEXT NOT NULL,
    is_default  BOOLEAN NOT NULL DEFAULT FALSE,
    CONSTRAINT fk_branch_repo FOREIGN KEY (repo_id)
        REFERENCES repo (id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS tag (
    id    INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    name  TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS commit_tag (
    tag_id          INTEGER NOT NULL,
    commit_hash_id  TEXT NOT NULL,
    PRIMARY KEY (tag_id, commit_hash_id),
    CONSTRAINT fk_commit_tag_tag FOREIGN KEY (tag_id)
        REFERENCES tag (id) ON DELETE CASCADE,
    CONSTRAINT fk_commit_tag_commit FOREIGN KEY (commit_hash_id)
        REFERENCES commit_meta (hash_id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS issue_comment (
    id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    issue_id    INTEGER NOT NULL,
    author_id   INTEGER NOT NULL,
    body        TEXT NOT NULL,
    created_at  TIMESTAMP NOT NULL,
    CONSTRAINT fk_issue_comment_issue FOREIGN KEY (issue_id)
        REFERENCES issue (id) ON DELETE CASCADE,
    CONSTRAINT fk_issue_comment_author FOREIGN KEY (author_id)
        REFERENCES "user" (id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS commit_issue (
    issue_id        INTEGER NOT NULL,
    commit_hash_id  TEXT NOT NULL,
    relation_type   TEXT NOT NULL,
    PRIMARY KEY (issue_id, commit_hash_id),
    CONSTRAINT fk_commit_issue_issue FOREIGN KEY (issue_id)
        REFERENCES issue (id) ON DELETE CASCADE,
    CONSTRAINT fk_commit_issue_commit FOREIGN KEY (commit_hash_id)
        REFERENCES commit_meta (hash_id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS issue_event (
    id              INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    issue_id        INTEGER NOT NULL,
    event_type      TEXT NOT NULL,
    created_at      TIMESTAMP NOT NULL,
    actor_id        INTEGER,
    comment_id      INTEGER,
    commit_hash_id  TEXT,
    from_status     TEXT,
    to_status       TEXT,
    assignee_id     INTEGER,
    CONSTRAINT fk_issue_event_issue FOREIGN KEY (issue_id)
        REFERENCES issue (id) ON DELETE CASCADE,
    CONSTRAINT fk_issue_event_actor FOREIGN KEY (actor_id)
        REFERENCES "user" (id) ON DELETE SET NULL,
    CONSTRAINT fk_issue_event_comment FOREIGN KEY (comment_id)
        REFERENCES issue_comment (id) ON DELETE SET NULL,
    CONSTRAINT fk_issue_event_commit FOREIGN KEY (commit_hash_id)
        REFERENCES commit_meta (hash_id) ON DELETE SET NULL,
    CONSTRAINT fk_issue_event_assignee FOREIGN KEY (assignee_id)
        REFERENCES "user" (id) ON DELETE SET NULL
);
