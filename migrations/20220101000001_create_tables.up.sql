-- Initial schema, ported from the former SeaORM migration
-- m20220101_000001_create_table.

CREATE TABLE IF NOT EXISTS repo (
    id          INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    name        TEXT NOT NULL,
    path        TEXT NOT NULL,
    remote_url  TEXT,
    created_at  TIMESTAMP NOT NULL
);

-- A user can sign in with a password, with one or more OAuth providers, or
-- both. password_hash is NULL for users who only ever signed in through a
-- provider. Each provider link is a row in oauth_account, so adding a
-- provider later (GitHub, GitLab, Google, ...) needs no schema change.
CREATE TABLE IF NOT EXISTS "user" (
    id             INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    username       TEXT NOT NULL,
    e_mail         TEXT NOT NULL,
    created_at     TIMESTAMP NOT NULL,
    last_login     TIMESTAMP,
    role           TEXT NOT NULL,
    -- Argon2 PHC string.
    password_hash  TEXT
);

-- Usernames and e-mail addresses are compared case-insensitively.
CREATE UNIQUE INDEX IF NOT EXISTS user_username_unique ON "user" (username COLLATE NOCASE);
CREATE UNIQUE INDEX IF NOT EXISTS user_e_mail_unique ON "user" (e_mail COLLATE NOCASE);

CREATE TABLE IF NOT EXISTS oauth_account (
    id                   INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    user_id              INTEGER NOT NULL,
    -- Short provider name, such as 'github'.
    provider             TEXT NOT NULL,
    -- The provider's stable id for the account (the OIDC 'sub', GitHub's numeric id, ...).
    provider_account_id  TEXT NOT NULL,
    -- What the provider reported at the last login, for display only.
    provider_username    TEXT,
    provider_e_mail      TEXT,
    access_token         TEXT,
    refresh_token        TEXT,
    token_expires_at     TIMESTAMP,
    created_at           TIMESTAMP NOT NULL,
    updated_at           TIMESTAMP NOT NULL,
    CONSTRAINT oauth_account_provider_unique UNIQUE (provider, provider_account_id),
    CONSTRAINT fk_oauth_account_user FOREIGN KEY (user_id)
        REFERENCES "user" (id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS oauth_account_user_id ON oauth_account (user_id);

-- Logged-in browser sessions. The cookie holds a random token; only its
-- SHA-256 is stored, so a leaked database does not hand out live sessions.
CREATE TABLE IF NOT EXISTS session (
    token_hash  TEXT PRIMARY KEY NOT NULL,
    user_id     INTEGER NOT NULL,
    created_at  TIMESTAMP NOT NULL,
    expires_at  TIMESTAMP NOT NULL,
    CONSTRAINT fk_session_user FOREIGN KEY (user_id)
        REFERENCES "user" (id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS session_user_id ON session (user_id);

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
