-- Timestamps use Unix microseconds for exact expiry comparisons.
CREATE TABLE public_api_tokens (
    id          TEXT PRIMARY KEY NOT NULL,
    team_id     TEXT REFERENCES teams(id) ON DELETE CASCADE,
    project_id  TEXT REFERENCES projects(id) ON DELETE CASCADE,
    mode        TEXT NOT NULL CHECK (mode IN ('read_only', 'read_write')),
    name        TEXT NOT NULL,
    issuer_id   TEXT REFERENCES users(id) ON DELETE SET NULL,
    created_at  INTEGER NOT NULL,
    expires_at  INTEGER,
    revoked_at  INTEGER,
    revision    INTEGER NOT NULL DEFAULT 1,
    secret_hash TEXT,
    CHECK (team_id IS NULL OR project_id IS NULL),
    CHECK (expires_at IS NULL OR expires_at > created_at),
    CHECK ((revoked_at IS NULL) = (secret_hash IS NOT NULL))
);

CREATE INDEX idx_public_api_tokens_team ON public_api_tokens (team_id);
CREATE INDEX idx_public_api_tokens_project ON public_api_tokens (project_id);
CREATE INDEX idx_public_api_tokens_issuer ON public_api_tokens (issuer_id);
