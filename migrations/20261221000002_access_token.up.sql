-- Personal access tokens: a secret a user hands to git (HTTP Basic auth)
-- instead of their password. Like sessions, only the token's SHA-256 is
-- stored, so a leaked database does not hand out working tokens; the token
-- itself is shown once, when it is created.
CREATE TABLE IF NOT EXISTS access_token (
    id            INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    user_id       INTEGER NOT NULL,
    name          TEXT NOT NULL,
    token_hash    TEXT NOT NULL UNIQUE,
    created_at    TIMESTAMP NOT NULL,
    last_used_at  TIMESTAMP,
    CONSTRAINT fk_access_token_user FOREIGN KEY (user_id)
        REFERENCES "user" (id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS access_token_user_id ON access_token (user_id);
