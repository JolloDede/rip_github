-- A commit is stored once per repository instead of once overall. Its hash
-- is the same in every repository that has it (a fork, a mirror, the same
-- history pushed twice), so hash_id alone cannot be the key: commit_meta
-- gets its own id, unique per (repo_id, hash_id), and the tables that
-- pointed at a commit by hash now point at that id.
--
-- SQLite cannot change a primary key in place, so the tables are rebuilt.
-- Order matters while foreign keys are on: the new referencing tables are
-- filled before the old ones are dropped, so dropping the old commit_meta
-- cascades into nothing. Renaming commit_meta_new rewrites the references
-- to it in the new tables.

CREATE TABLE commit_meta_new (
    id         INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    hash_id    TEXT NOT NULL,
    author     TEXT NOT NULL,
    message    TEXT NOT NULL,
    timestamp  TIMESTAMP NOT NULL,
    refs       TEXT,
    repo_id    INTEGER NOT NULL,
    author_id  INTEGER,
    CONSTRAINT commit_repo_hash_unique UNIQUE (repo_id, hash_id),
    CONSTRAINT fk_commit_repo FOREIGN KEY (repo_id)
        REFERENCES repo (id) ON DELETE CASCADE,
    CONSTRAINT fk_commit_author FOREIGN KEY (author_id)
        REFERENCES author (id) ON DELETE SET NULL
);
INSERT INTO commit_meta_new (hash_id, author, message, timestamp, refs, repo_id, author_id)
    SELECT hash_id, author, message, timestamp, refs, repo_id, author_id FROM commit_meta;

-- Finding every repository that has a commit, by hash.
CREATE INDEX commit_meta_hash_id ON commit_meta_new (hash_id);

CREATE TABLE commit_tag_new (
    tag_id     INTEGER NOT NULL,
    commit_id  INTEGER NOT NULL,
    PRIMARY KEY (tag_id, commit_id),
    CONSTRAINT fk_commit_tag_tag FOREIGN KEY (tag_id)
        REFERENCES tag (id) ON DELETE CASCADE,
    CONSTRAINT fk_commit_tag_commit FOREIGN KEY (commit_id)
        REFERENCES commit_meta_new (id) ON DELETE CASCADE
);
INSERT INTO commit_tag_new (tag_id, commit_id)
    SELECT ct.tag_id, c.id FROM commit_tag ct JOIN commit_meta_new c ON c.hash_id = ct.commit_hash_id;

CREATE TABLE commit_issue_new (
    issue_id       INTEGER NOT NULL,
    commit_id      INTEGER NOT NULL,
    relation_type  TEXT NOT NULL,
    PRIMARY KEY (issue_id, commit_id),
    CONSTRAINT fk_commit_issue_issue FOREIGN KEY (issue_id)
        REFERENCES issue (id) ON DELETE CASCADE,
    CONSTRAINT fk_commit_issue_commit FOREIGN KEY (commit_id)
        REFERENCES commit_meta_new (id) ON DELETE CASCADE
);
INSERT INTO commit_issue_new (issue_id, commit_id, relation_type)
    SELECT ci.issue_id, c.id, ci.relation_type
    FROM commit_issue ci JOIN commit_meta_new c ON c.hash_id = ci.commit_hash_id;

CREATE TABLE issue_event_new (
    id              INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    issue_id        INTEGER NOT NULL,
    event_type      TEXT NOT NULL,
    created_at      TIMESTAMP NOT NULL,
    actor_id        INTEGER,
    comment_id      INTEGER,
    commit_id       INTEGER,
    from_status     TEXT,
    to_status       TEXT,
    assignee_id     INTEGER,
    CONSTRAINT fk_issue_event_issue FOREIGN KEY (issue_id)
        REFERENCES issue (id) ON DELETE CASCADE,
    CONSTRAINT fk_issue_event_actor FOREIGN KEY (actor_id)
        REFERENCES "user" (id) ON DELETE SET NULL,
    CONSTRAINT fk_issue_event_comment FOREIGN KEY (comment_id)
        REFERENCES issue_comment (id) ON DELETE SET NULL,
    CONSTRAINT fk_issue_event_commit FOREIGN KEY (commit_id)
        REFERENCES commit_meta_new (id) ON DELETE SET NULL,
    CONSTRAINT fk_issue_event_assignee FOREIGN KEY (assignee_id)
        REFERENCES "user" (id) ON DELETE SET NULL
);
INSERT INTO issue_event_new (id, issue_id, event_type, created_at, actor_id, comment_id,
                             commit_id, from_status, to_status, assignee_id)
    SELECT e.id, e.issue_id, e.event_type, e.created_at, e.actor_id, e.comment_id,
           c.id, e.from_status, e.to_status, e.assignee_id
    FROM issue_event e LEFT JOIN commit_meta_new c ON c.hash_id = e.commit_hash_id;

DROP TABLE commit_tag;
DROP TABLE commit_issue;
DROP TABLE issue_event;
DROP TABLE commit_meta;

ALTER TABLE commit_meta_new RENAME TO commit_meta;
ALTER TABLE commit_tag_new RENAME TO commit_tag;
ALTER TABLE commit_issue_new RENAME TO commit_issue;
ALTER TABLE issue_event_new RENAME TO issue_event;
