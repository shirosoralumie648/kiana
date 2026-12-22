-- Opt in per authenticated browser. Pending state is deleted on unsubscribe,
-- session expiry or logout. Only ticket digests are queued, never user content.
ALTER TABLE pm_push ADD COLUMN combine INTEGER NOT NULL DEFAULT 0 CHECK (combine IN (0,1));
ALTER TABLE pm_push ADD COLUMN hold_until INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push ADD COLUMN due_at INTEGER;
ALTER TABLE pm_push ADD COLUMN pending TEXT NOT NULL DEFAULT '{}';
ALTER TABLE pm_push ADD COLUMN delivered_count INTEGER NOT NULL DEFAULT 0;
ALTER TABLE pm_push ADD COLUMN urgent TEXT CHECK (urgent IN ('approval','review'));
ALTER TABLE pm_push ADD COLUMN urgent_until INTEGER NOT NULL DEFAULT 0;
CREATE INDEX push_pending ON pm_push(desk,due_at) WHERE due_at IS NOT NULL;
