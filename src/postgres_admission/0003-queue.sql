ALTER TABLE reddington_pure.runs ADD COLUMN replay_of BIGINT REFERENCES reddington_pure.runs(id);
CREATE INDEX pure_workflow_run_history ON reddington_pure.runs(workflow_id,id DESC);
UPDATE reddington_pure.metadata SET version=3 WHERE singleton;
