-- A trusted push device has no browser session to hang quota and notice
-- alerts on, so it keeps its own opt-in and its own waiting alerts.
ALTER TABLE pm_push_device ADD COLUMN quota_opted_at INTEGER;
ALTER TABLE pm_push_device ADD COLUMN quota_pending INTEGER NOT NULL DEFAULT 0 CHECK (quota_pending IN (0,1));
ALTER TABLE pm_push_device ADD COLUMN notice_at INTEGER;
