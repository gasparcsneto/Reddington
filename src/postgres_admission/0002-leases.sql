ALTER TABLE reddington_pure.runs ADD COLUMN finished_ms BIGINT;
ALTER TABLE reddington_pure.steps
    ADD COLUMN epoch BIGINT NOT NULL DEFAULT 0 CHECK (epoch >= 0),
    ADD COLUMN attempt INTEGER NOT NULL DEFAULT 0 CHECK (attempt >= 0),
    ADD COLUMN worker TEXT,
    ADD COLUMN deadline_ms BIGINT,
    ADD COLUMN output TEXT,
    ADD COLUMN failure TEXT;
ALTER TABLE reddington_pure.events ADD COLUMN node_id TEXT, ADD COLUMN worker TEXT;
CREATE INDEX pure_ready_steps ON reddington_pure.steps(ready_ms,run_id,node_id) WHERE state='ready';
CREATE INDEX pure_expiring_steps ON reddington_pure.steps(deadline_ms) WHERE state='leased';
UPDATE reddington_pure.metadata SET version=2 WHERE singleton;
