-- A manual pause belongs to one subscription, independently of desk filters,
-- quiet hours and the existing Later/digest deadlines. Existing rows stay active.
ALTER TABLE pm_push ADD COLUMN pause_until INTEGER NOT NULL DEFAULT 0 CHECK (pause_until >= 0);
ALTER TABLE pm_push_device ADD COLUMN pause_until INTEGER NOT NULL DEFAULT 0 CHECK (pause_until >= 0);
-- These queues are separate so ending a pause cannot shorten a pre-existing
-- workspace quiet-hours or browser Later deadline.
ALTER TABLE pm_push ADD COLUMN paused_items TEXT NOT NULL DEFAULT '[]';
ALTER TABLE pm_push ADD COLUMN paused_pending TEXT NOT NULL DEFAULT '{}';
ALTER TABLE pm_push_device ADD COLUMN paused_items TEXT NOT NULL DEFAULT '[]';
ALTER TABLE pm_push_device ADD COLUMN paused_pending TEXT NOT NULL DEFAULT '{}';
-- Notice time permits the existing staleness window to be enforced on resume.
ALTER TABLE pm_push ADD COLUMN paused_notice_at INTEGER;
ALTER TABLE pm_push ADD COLUMN paused_quota INTEGER NOT NULL DEFAULT 0 CHECK (paused_quota IN (0,1));
ALTER TABLE pm_push_device ADD COLUMN paused_notice_at INTEGER;
ALTER TABLE pm_push_device ADD COLUMN paused_quota INTEGER NOT NULL DEFAULT 0 CHECK (paused_quota IN (0,1));
-- A wake stays recoverable until its subscription acknowledges the snapshot.
ALTER TABLE pm_push ADD COLUMN pause_summary TEXT NOT NULL DEFAULT '{}';
ALTER TABLE pm_push ADD COLUMN pause_recover INTEGER NOT NULL DEFAULT 0 CHECK (pause_recover IN (0,1));
ALTER TABLE pm_push ADD COLUMN inflight_id TEXT;
ALTER TABLE pm_push ADD COLUMN inflight_body TEXT;
ALTER TABLE pm_push ADD COLUMN inflight_until INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push_device ADD COLUMN pause_summary TEXT NOT NULL DEFAULT '{}';
ALTER TABLE pm_push_device ADD COLUMN pause_recover INTEGER NOT NULL DEFAULT 0 CHECK (pause_recover IN (0,1));
ALTER TABLE pm_push_device ADD COLUMN inflight_id TEXT;
ALTER TABLE pm_push_device ADD COLUMN inflight_body TEXT;
ALTER TABLE pm_push_device ADD COLUMN inflight_until INTEGER NOT NULL DEFAULT 0;
-- Versions keep an ACK from clearing a newer notice or quota event.
ALTER TABLE pm_push ADD COLUMN notice_generation INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push ADD COLUMN quota_generation INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push_device ADD COLUMN notice_generation INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push_device ADD COLUMN quota_generation INTEGER NOT NULL DEFAULT 0;
-- Quiet hours can defer an otherwise resumed batch without changing the
-- user's manual pause deadline or original Later preference.
ALTER TABLE pm_push ADD COLUMN pause_retry_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push_device ADD COLUMN pause_retry_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push ADD COLUMN inflight_ready INTEGER NOT NULL DEFAULT 0 CHECK (inflight_ready IN (0,1));
ALTER TABLE pm_push_device ADD COLUMN inflight_ready INTEGER NOT NULL DEFAULT 0 CHECK (inflight_ready IN (0,1));
-- A pre-existing digest can have a deadline different from deliveries queued
-- during the pause; keep its identity and retry time separate.
ALTER TABLE pm_push ADD COLUMN pause_due TEXT NOT NULL DEFAULT '{}';
ALTER TABLE pm_push ADD COLUMN pause_due_retry_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push_device ADD COLUMN pause_due TEXT NOT NULL DEFAULT '{}';
ALTER TABLE pm_push_device ADD COLUMN pause_due_retry_at INTEGER NOT NULL DEFAULT 0;
-- Old versions may have a category-only completed-work wake without IDs.
ALTER TABLE pm_push ADD COLUMN pause_legacy_summary INTEGER NOT NULL DEFAULT 0 CHECK (pause_legacy_summary IN (0,1));
ALTER TABLE pm_push_device ADD COLUMN pause_legacy_summary INTEGER NOT NULL DEFAULT 0 CHECK (pause_legacy_summary IN (0,1));
-- Track deferred notice deliveries per subscription without marking them read
-- or delivered. Subscription identities are digests; endpoints are not copied.
CREATE TABLE notice_push_deferred (
    delivery_id TEXT NOT NULL REFERENCES notice_delivery(id) ON DELETE CASCADE,
    session_digest TEXT NOT NULL,
    trusted INTEGER NOT NULL CHECK(trusted IN (0,1)),
    generation INTEGER NOT NULL,
    at_ms INTEGER NOT NULL,
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','acknowledged','invalid')),
    PRIMARY KEY(delivery_id,session_digest,trusted)
) STRICT;
CREATE INDEX notice_push_deferred_subscription
    ON notice_push_deferred(session_digest,trusted,generation);
-- Fair, bounded fallback scheduling when the per-account alarm was unavailable.
ALTER TABLE pm_push ADD COLUMN alarm_retry_at INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push_device ADD COLUMN alarm_retry_at INTEGER NOT NULL DEFAULT 0;
-- Transport success does not mean a browser displayed or acknowledged a wake.
ALTER TABLE pm_push ADD COLUMN inflight_attempts INTEGER NOT NULL DEFAULT 0 CHECK (inflight_attempts >= 0);
ALTER TABLE pm_push_device ADD COLUMN inflight_attempts INTEGER NOT NULL DEFAULT 0 CHECK (inflight_attempts >= 0);
-- An ACK applies only to the exact serialized lease version it observed.
ALTER TABLE pm_push ADD COLUMN inflight_version TEXT;
ALTER TABLE pm_push_device ADD COLUMN inflight_version TEXT;
