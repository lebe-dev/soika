CREATE TABLE issue_mute_schedules (
    issue_id UUID PRIMARY KEY REFERENCES issues(id) ON DELETE CASCADE,
    start_minute INTEGER NOT NULL CHECK (start_minute >= 0 AND start_minute < 1440),
    end_minute INTEGER NOT NULL CHECK (end_minute >= 0 AND end_minute < 1440 AND end_minute <> start_minute),
    timezone TEXT NOT NULL,
    version UUID NOT NULL,
    pending BOOLEAN NOT NULL DEFAULT FALSE
);
