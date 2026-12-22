ALTER TABLE model_requests ADD COLUMN device_id TEXT;
ALTER TABLE model_requests ADD COLUMN source TEXT NOT NULL DEFAULT 'legacy';
ALTER TABLE model_requests ADD COLUMN cache_read_tokens INTEGER;
ALTER TABLE model_requests ADD COLUMN cache_write_tokens INTEGER;
ALTER TABLE model_requests ADD COLUMN reasoning_tokens INTEGER;
ALTER TABLE model_requests ADD COLUMN price_version TEXT;
ALTER TABLE model_requests ADD COLUMN price_snapshot TEXT;
ALTER TABLE model_requests ADD COLUMN cost_micros INTEGER;
ALTER TABLE model_requests ADD COLUMN first_output_ms INTEGER;
ALTER TABLE model_requests ADD COLUMN elapsed_ms INTEGER;
ALTER TABLE model_requests ADD COLUMN streamed INTEGER;
ALTER TABLE model_requests ADD COLUMN finish TEXT;
ALTER TABLE model_requests ADD COLUMN error_class TEXT;
ALTER TABLE model_requests ADD COLUMN admitted INTEGER NOT NULL DEFAULT 1;
CREATE INDEX model_requests_console_cursor ON model_requests(account_id,started_ms DESC,id DESC);

CREATE TABLE model_usage_daily (
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  day INTEGER NOT NULL,
  model TEXT NOT NULL,
  api TEXT NOT NULL,
  device TEXT NOT NULL,
  source TEXT NOT NULL,
  requests INTEGER NOT NULL,
  succeeded INTEGER NOT NULL,
  input_tokens INTEGER NOT NULL,
  output_tokens INTEGER NOT NULL,
  cache_read_tokens INTEGER NOT NULL,
  cache_write_tokens INTEGER NOT NULL,
  reasoning_tokens INTEGER NOT NULL,
  cost_micros INTEGER NOT NULL,
  unknown_cost INTEGER NOT NULL,
  PRIMARY KEY (account_id,day,model,api,device,source)
) STRICT;
CREATE INDEX model_usage_expiry ON model_usage_daily(day);
INSERT INTO model_usage_daily
SELECT account_id, started_ms / 86400000 * 86400000, model, api, '', source,
       count(*), sum(status=200), coalesce(sum(input_tokens),0), coalesce(sum(output_tokens),0),
       0, 0, 0, 0, count(*)
FROM model_requests GROUP BY account_id, started_ms / 86400000, model, api, source;

UPDATE model_requests SET
    finish=CASE WHEN status=0 THEN 'unfinished' WHEN status=200 THEN 'completed' ELSE 'upstream_error' END,
    error_class=CASE WHEN status=0 THEN 'unfinished' ELSE NULL END;

CREATE TRIGGER model_requests_admission AFTER INSERT ON model_requests WHEN NEW.admitted=1
BEGIN
  INSERT INTO model_usage_daily VALUES (
    NEW.account_id, NEW.started_ms / 86400000 * 86400000, NEW.model, NEW.api, coalesce(NEW.device_id,''), NEW.source,
    1, 0, 0, 0, 0, 0, 0, 0, 1
  ) ON CONFLICT(account_id,day,model,api,device,source) DO UPDATE SET
    requests=requests+1, unknown_cost=unknown_cost+1;
END;
CREATE TRIGGER model_requests_settlement AFTER UPDATE OF finish ON model_requests
WHEN OLD.finish IS NULL AND NEW.finish IS NOT NULL AND NEW.admitted=1
BEGIN
  UPDATE model_usage_daily SET
    succeeded=succeeded+(NEW.status=200),
    input_tokens=input_tokens+coalesce(NEW.input_tokens,0), output_tokens=output_tokens+coalesce(NEW.output_tokens,0),
    cache_read_tokens=cache_read_tokens+coalesce(NEW.cache_read_tokens,0), cache_write_tokens=cache_write_tokens+coalesce(NEW.cache_write_tokens,0),
    reasoning_tokens=reasoning_tokens+coalesce(NEW.reasoning_tokens,0),
    cost_micros=cost_micros+coalesce(NEW.cost_micros,0), unknown_cost=unknown_cost-(NEW.cost_micros IS NOT NULL)
  WHERE account_id=NEW.account_id AND day=NEW.started_ms / 86400000 * 86400000 AND model=NEW.model
    AND api=NEW.api AND device=coalesce(NEW.device_id,'') AND source=NEW.source;
END;
