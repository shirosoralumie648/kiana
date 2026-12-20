-- The catalog can change. Record the selected protocol at admission time
-- and leave historical requests unattributed instead of guessing from an ID.
ALTER TABLE model_requests ADD COLUMN api TEXT NOT NULL DEFAULT 'legacy';
