CREATE TABLE IF NOT EXISTS reddington_pure.workflows (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    revision BIGINT
);
CREATE TABLE IF NOT EXISTS reddington_pure.revisions (
    workflow_id TEXT NOT NULL REFERENCES reddington_pure.workflows(id),
    revision BIGINT NOT NULL,
    document TEXT NOT NULL,
    PRIMARY KEY(workflow_id, revision)
);
CREATE TABLE IF NOT EXISTS reddington_pure.runs (
    id BIGINT GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    workflow_id TEXT NOT NULL,
    revision BIGINT NOT NULL,
    idempotency_key TEXT,
    input TEXT NOT NULL,
    state TEXT NOT NULL,
    created_ms BIGINT NOT NULL,
    FOREIGN KEY(workflow_id, revision) REFERENCES reddington_pure.revisions(workflow_id, revision),
    UNIQUE(workflow_id, idempotency_key)
);
CREATE TABLE IF NOT EXISTS reddington_pure.steps (
    run_id BIGINT NOT NULL REFERENCES reddington_pure.runs(id),
    node_id TEXT NOT NULL,
    parent_id TEXT,
    state TEXT NOT NULL,
    ready_ms BIGINT NOT NULL,
    PRIMARY KEY(run_id, node_id)
);
CREATE TABLE IF NOT EXISTS reddington_pure.events (
    run_id BIGINT NOT NULL REFERENCES reddington_pure.runs(id),
    sequence BIGINT NOT NULL,
    kind TEXT NOT NULL,
    time_ms BIGINT NOT NULL,
    PRIMARY KEY(run_id, sequence)
);
