-- Public keys users sign in to the git SSH server with. The server looks a
-- key up by its fingerprint, so a key can belong to only one user.
-- public_key is the OpenSSH line without the comment ("ssh-ed25519 AAAA...").
CREATE TABLE ssh_key (
    id            INTEGER PRIMARY KEY AUTOINCREMENT NOT NULL,
    user_id       INTEGER NOT NULL,
    name          TEXT NOT NULL,
    public_key    TEXT NOT NULL,
    -- "SHA256:<base64>", as `ssh-keygen -l` prints it.
    fingerprint   TEXT NOT NULL,
    created_at    TIMESTAMP NOT NULL,
    last_used_at  TIMESTAMP,
    CONSTRAINT ssh_key_fingerprint_unique UNIQUE (fingerprint),
    CONSTRAINT fk_ssh_key_user FOREIGN KEY (user_id)
        REFERENCES "user" (id) ON DELETE CASCADE
);

CREATE INDEX ssh_key_user_id ON ssh_key (user_id);
