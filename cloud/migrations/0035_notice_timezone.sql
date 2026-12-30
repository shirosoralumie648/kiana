ALTER TABLE notice_quiet ADD COLUMN timezone TEXT;
ALTER TABLE notice_quiet ADD COLUMN revision INTEGER NOT NULL DEFAULT 0;
-- The deadline before quiet hours delayed the job, kept separately from retry backoff.
ALTER TABLE notice_delivery ADD COLUMN quiet_original_due INTEGER;
-- Before this migration a quiet delay did not change attempts or updated_at.
-- Recover deadlines later than the known grouping/retry deadline. Push jobs
-- handed to a subscription still belong to its pause/ACK queue. Jobs without
-- an association must check current device pauses again in notice_wake.
UPDATE notice_delivery
SET quiet_original_due=CASE WHEN attempts=0 THEN closed_at
    ELSE updated_at + (900000 << (attempts-1)) END
WHERE state='pending' AND (attempts=0 OR (last_result='temporary' AND attempts BETWEEN 1 AND 4 AND updated_at IS NOT NULL))
  AND due_at > CASE WHEN attempts=0 THEN closed_at ELSE updated_at + (900000 << (attempts-1)) END
  AND NOT EXISTS(SELECT 1 FROM notice_push_deferred d WHERE d.delivery_id=notice_delivery.id);
