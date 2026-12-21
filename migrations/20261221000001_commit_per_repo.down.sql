-- Back to one commit_meta row per hash. Where several repositories have the
-- same commit, only the row stored first is kept, and the links to the
-- others move to it or, where that would duplicate a link, are dropped.

CREATE TABLE commit_meta_old (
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
INSERT INTO commit_meta_old (hash_id, author, message, timestamp, refs, repo_id, author_id)
    SELECT hash_id, author, message, timestamp, refs, repo_id, author_id
    FROM commit_meta WHERE id IN (SELECT MIN(id) FROM commit_meta GROUP BY hash_id);

CREATE TABLE commit_tag_old (
    tag_id          INTEGER NOT NULL,
    commit_hash_id  TEXT NOT NULL,
    PRIMARY KEY (tag_id, commit_hash_id),
    CONSTRAINT fk_commit_tag_tag FOREIGN KEY (tag_id)
        REFERENCES tag (id) ON DELETE CASCADE,
    CONSTRAINT fk_commit_tag_commit FOREIGN KEY (commit_hash_id)
        REFERENCES commit_meta_old (hash_id) ON DELETE CASCADE
);
INSERT OR IGNORE INTO commit_tag_old (tag_id, commit_hash_id)
    SELECT ct.tag_id, c.hash_id FROM commit_tag ct JOIN commit_meta c ON c.id = ct.commit_id;

CREATE TABLE commit_issue_old (
    issue_id        INTEGER NOT NULL,
    commit_hash_id  TEXT NOT NULL,
    relation_type   TEXT NOT NULL,
    PRIMARY KEY (issue_id, commit_hash_id),
    CONSTRAINT fk_commit_issue_issue FOREIGN KEY (issue_id)
        REFERENCES issue (id) ON DELETE CASCADE,
    CONSTRAINT fk_commit_issue_commit FOREIGN KEY (commit_hash_id)
        REFERENCES commit_meta_old (hash_id) ON DELETE CASCADE
);
INSERT OR IGNORE INTO commit_issue_old (issue_id, commit_hash_id, relation_type)
    SELECT ci.issue_id, c.hash_id, ci.relation_type
    FROM commit_issue ci JOIN commit_meta c ON c.id = ci.commit_id;

CREATE TABLE issue_event_old (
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
        REFERENCES commit_meta_old (hash_id) ON DELETE SET NULL,
    CONSTRAINT fk_issue_event_assignee FOREIGN KEY (assignee_id)
        REFERENCES "user" (id) ON DELETE SET NULL
);
INSERT INTO issue_event_old (id, issue_id, event_type, created_at, actor_id, comment_id,
                             commit_hash_id, from_status, to_status, assignee_id)
    SELECT e.id, e.issue_id, e.event_type, e.created_at, e.actor_id, e.comment_id,
           c.hash_id, e.from_status, e.to_status, e.assignee_id
    FROM issue_event e LEFT JOIN commit_meta c ON c.id = e.commit_id;

DROP TABLE commit_tag;
DROP TABLE commit_issue;
DROP TABLE issue_event;
DROP TABLE commit_meta;

ALTER TABLE commit_meta_old RENAME TO commit_meta;
ALTER TABLE commit_tag_old RENAME TO commit_tag;
ALTER TABLE commit_issue_old RENAME TO commit_issue;
ALTER TABLE issue_event_old RENAME TO issue_event;
