ALTER TABLE reddington_pure.steps ADD COLUMN worker_principal TEXT
    CHECK (worker_principal IS NULL OR (state='leased' AND worker IS NOT NULL AND worker=worker_principal));
UPDATE reddington_pure.metadata SET version=4 WHERE singleton;
