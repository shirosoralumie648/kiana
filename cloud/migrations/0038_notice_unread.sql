-- Keep the existing last_result constraint and expose the read-only skip separately.
ALTER TABLE notice_delivery ADD COLUMN skipped_read INTEGER NOT NULL DEFAULT 0 CHECK(skipped_read IN (0,1));

-- The option is separate from channel preferences so old clients can continue
-- updating channels without silently resetting it.
CREATE TABLE notice_unread_option (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    progress_email INTEGER NOT NULL CHECK(progress_email IN (0,1))
) STRICT;

-- A batch is frozen only after quiet hours. Its id remains the mail adapter's
-- idempotency key across retries, lease expiration and Worker restarts.
CREATE TABLE notice_unread_batch (
    id TEXT PRIMARY KEY DEFAULT (lower(hex(randomblob(16)))),
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    due_at INTEGER NOT NULL,
    quiet_original_due INTEGER,
    lease_until INTEGER NOT NULL DEFAULT 0,
    generation INTEGER NOT NULL DEFAULT 0,
    attempts INTEGER NOT NULL DEFAULT 0,
    cutoff INTEGER,
    address_id TEXT,
    completed_at INTEGER,
    state TEXT NOT NULL DEFAULT 'pending' CHECK(state IN ('pending','complete'))
) STRICT;
CREATE UNIQUE INDEX notice_unread_batch_active ON notice_unread_batch(account_id) WHERE state='pending';
CREATE TABLE notice_unread_member (
    batch_id TEXT NOT NULL REFERENCES notice_unread_batch(id) ON DELETE CASCADE,
    delivery_id TEXT PRIMARY KEY REFERENCES notice_delivery(id) ON DELETE CASCADE
) STRICT;
CREATE INDEX notice_unread_member_by_batch ON notice_unread_member(batch_id,delivery_id);

-- Record which events were actually eligible for each email window. Existing
-- pending windows predate this mapping and are conservatively backfilled.
CREATE INDEX notice_events_delivery_window ON notice_events(account_id,category,at_ms);
CREATE TABLE notice_email_event (
    delivery_id TEXT NOT NULL REFERENCES notice_delivery(id) ON DELETE CASCADE,
    event_id INTEGER NOT NULL REFERENCES notice_events(id) ON DELETE CASCADE,
    PRIMARY KEY(delivery_id,event_id)
) STRICT;
CREATE INDEX notice_email_event_by_event ON notice_email_event(event_id);
INSERT INTO notice_email_event(delivery_id,event_id)
SELECT d.id,e.id FROM notice_delivery d JOIN notice_events e
  ON e.account_id=d.account_id AND e.category=d.category
  AND e.at_ms>=d.closed_at-900000 AND e.at_ms<d.closed_at
WHERE d.channel='email' AND d.category='progress' AND d.state='pending' AND e.kind='task_progress';

-- Only mapped, ordinary, unattempted progress windows can change delivery
-- identity. Unmapped legacy jobs and retries keep their original mail key.
CREATE VIEW notice_unread_candidate AS
SELECT d.id FROM notice_delivery d JOIN notice_unread_option o ON o.account_id=d.account_id
JOIN notice_preferences p ON p.account_id=d.account_id AND p.category='progress'
WHERE d.category='progress' AND d.channel='email' AND d.state='pending'
  AND d.attempts=0 AND d.address_id IS NULL AND o.progress_email=1 AND p.email=1
  AND EXISTS(SELECT 1 FROM notice_email_event x WHERE x.delivery_id=d.id);

CREATE TABLE notice_unread_event (
    batch_id TEXT NOT NULL REFERENCES notice_unread_batch(id) ON DELETE CASCADE,
    event_id INTEGER NOT NULL REFERENCES notice_events(id) ON DELETE CASCADE,
    PRIMARY KEY(batch_id,event_id)
) STRICT;
CREATE TABLE notice_unread_late (
    event_id INTEGER PRIMARY KEY REFERENCES notice_events(id) ON DELETE CASCADE,
    batch_id TEXT REFERENCES notice_unread_batch(id) ON DELETE CASCADE
) STRICT;
CREATE INDEX notice_unread_late_by_batch ON notice_unread_late(batch_id,event_id);

-- Share the exact membership/read predicate between preparation and the
-- final guarded send. The first branch contains frozen windows, the second
-- contains later arrivals on already frozen windows.
CREATE VIEW notice_unread_remaining AS
SELECT x.batch_id,e.account_id,d.closed_at FROM (
    SELECT batch_id,event_id FROM notice_unread_event
    UNION ALL
    SELECT batch_id,event_id FROM notice_unread_late WHERE batch_id IS NOT NULL
) x JOIN notice_events e ON e.id=x.event_id
JOIN notice_email_event m ON m.event_id=e.id
JOIN notice_delivery d ON d.id=m.delivery_id AND d.account_id=e.account_id
WHERE e.category='progress' AND e.kind='task_progress' AND d.channel='email'
  AND (e.in_inbox=0 OR e.read_at IS NULL);

DROP TRIGGER notice_record_channels;
CREATE TRIGGER notice_record_channels AFTER INSERT ON notice_events BEGIN
    INSERT OR IGNORE INTO notice_delivery(account_id,category,channel,closed_at,due_at)
      SELECT NEW.account_id,NEW.category,channel,(NEW.at_ms/900000+1)*900000,(NEW.at_ms/900000+1)*900000
      FROM (SELECT 'email' AS channel,email AS enabled FROM notice_preferences
              WHERE account_id=NEW.account_id AND category=NEW.category
            UNION ALL
            SELECT 'push' AS channel,push AS enabled FROM notice_preferences
              WHERE account_id=NEW.account_id AND category=NEW.category)
      WHERE enabled=1;
    INSERT OR IGNORE INTO notice_email_event(delivery_id,event_id)
      SELECT d.id,NEW.id FROM notice_delivery d JOIN notice_preferences p
        ON p.account_id=NEW.account_id AND p.category=NEW.category AND p.email=1
      WHERE NEW.category='progress' AND NEW.kind='task_progress' AND d.account_id=NEW.account_id AND d.category=NEW.category
        AND d.channel='email' AND d.closed_at=(NEW.at_ms/900000+1)*900000;
    -- A frozen/finished window cannot accept another event as a member of the
    -- old batch. Queue that event separately for a later batch.
    INSERT OR IGNORE INTO notice_unread_late(event_id)
      SELECT NEW.id FROM notice_delivery d JOIN notice_preferences p
        ON p.account_id=NEW.account_id AND p.category='progress' AND p.email=1
      LEFT JOIN notice_unread_option o ON o.account_id=NEW.account_id
      WHERE NEW.category='progress' AND NEW.kind='task_progress' AND d.account_id=NEW.account_id AND d.category=NEW.category
        AND d.channel='email' AND d.closed_at=(NEW.at_ms/900000+1)*900000
        AND (EXISTS(SELECT 1 FROM notice_unread_member m WHERE m.delivery_id=d.id)
          OR (d.state<>'pending' AND coalesce(o.progress_email,0)=1));
END;
