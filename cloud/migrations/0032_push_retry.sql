-- An acknowledged failure waits in the ordinary queue before another wake.
-- Overflow is a one-shot reminder and may be held during account quiet hours.
ALTER TABLE pm_push ADD COLUMN inflight_retry INTEGER NOT NULL DEFAULT 0 CHECK(inflight_retry IN (0,1));
ALTER TABLE pm_push_device ADD COLUMN inflight_retry INTEGER NOT NULL DEFAULT 0 CHECK(inflight_retry IN (0,1));
ALTER TABLE pm_push ADD COLUMN item_overflow INTEGER NOT NULL DEFAULT 0 CHECK(item_overflow IN (0,1));
ALTER TABLE pm_push_device ADD COLUMN item_overflow INTEGER NOT NULL DEFAULT 0 CHECK(item_overflow IN (0,1));
ALTER TABLE pm_push ADD COLUMN paused_overflow INTEGER NOT NULL DEFAULT 0 CHECK(paused_overflow IN (0,1));
ALTER TABLE pm_push_device ADD COLUMN paused_overflow INTEGER NOT NULL DEFAULT 0 CHECK(paused_overflow IN (0,1));
