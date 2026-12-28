-- People who confirmed their address by choosing a password with an emailed link.
CREATE TABLE accounts (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- Trimmed and in lower case.
    email TEXT NOT NULL UNIQUE,
    -- An Argon2id hash.
    password TEXT NOT NULL,
    -- Copied into each session. Adding one signs out everywhere.
    version BIGINT NOT NULL DEFAULT 1,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Links that were sent and not used yet. `token` is a hash: the link itself is only in the email.
CREATE TABLE account_links (
    token TEXT PRIMARY KEY,
    email TEXT NOT NULL,
    -- Seconds since 1970.
    expires_at BIGINT NOT NULL
);

CREATE INDEX account_links_email ON account_links (email);
