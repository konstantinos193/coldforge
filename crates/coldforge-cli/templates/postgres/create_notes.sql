-- Migrations run at startup, in file name order, each one once. Add the next change as a new
-- file with the next number; never edit a file that has been applied.
CREATE TABLE notes (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    body TEXT NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
