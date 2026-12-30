-- Retained receipts may not prove historical completeness.
ALTER TABLE model_usage_daily ADD COLUMN unknown_search_cost INTEGER NOT NULL DEFAULT 0;
ALTER TABLE model_usage_daily ADD COLUMN unverified_search_cost INTEGER NOT NULL DEFAULT 0;
UPDATE model_usage_daily AS d SET
  unknown_search_cost = coalesce((
    SELECT CASE WHEN count(*) = d.requests THEN sum(r.search_requested=1 AND r.search_cost_micros IS NULL)
                ELSE sum(r.finish IS NULL AND r.search_requested=1) END
    FROM model_requests AS r WHERE r.admitted=1 AND r.account_id=d.account_id
      AND r.started_ms>=d.day AND r.started_ms<d.day+86400000 AND r.model=d.model AND r.api=d.api
      AND coalesce(r.device_id,'')=d.device AND r.source=d.source AND coalesce(r.api_key_id,'')=d.api_key
  ), 0),
  unverified_search_cost = CASE WHEN (
    SELECT count(*) FROM model_requests AS r WHERE r.admitted=1 AND r.account_id=d.account_id
      AND r.started_ms>=d.day AND r.started_ms<d.day+86400000 AND r.model=d.model AND r.api=d.api
      AND coalesce(r.device_id,'')=d.device AND r.source=d.source AND coalesce(r.api_key_id,'')=d.api_key
  ) = d.requests THEN 0 ELSE d.requests - coalesce((
    SELECT sum(r.finish IS NULL AND r.search_requested=1) FROM model_requests AS r
    WHERE r.admitted=1 AND r.account_id=d.account_id AND r.started_ms>=d.day
      AND r.started_ms<d.day+86400000 AND r.model=d.model AND r.api=d.api
      AND coalesce(r.device_id,'')=d.device AND r.source=d.source AND coalesce(r.api_key_id,'')=d.api_key
  ), 0) END;
DROP TRIGGER model_requests_admission;
DROP TRIGGER model_requests_settlement;
CREATE TRIGGER model_requests_admission AFTER INSERT ON model_requests WHEN NEW.admitted=1
BEGIN
  INSERT INTO model_usage_daily VALUES (
    NEW.account_id, NEW.started_ms / 86400000 * 86400000, NEW.model, NEW.api, coalesce(NEW.device_id,''), NEW.source,
    1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, coalesce(NEW.api_key_id,''), NEW.search_requested, NEW.search_requested, 0
  ) ON CONFLICT(account_id,day,model,api,device,source,api_key) DO UPDATE SET
    requests=requests+1, unknown_cost=unknown_cost+1, unknown_search=unknown_search+NEW.search_requested,
    unknown_search_cost=unknown_search_cost+NEW.search_requested;
END;
CREATE TRIGGER model_requests_settlement AFTER UPDATE OF finish ON model_requests
WHEN OLD.finish IS NULL AND NEW.finish IS NOT NULL AND NEW.admitted=1
BEGIN
  UPDATE model_usage_daily SET
    succeeded=succeeded+(NEW.status=200),
    input_tokens=input_tokens+coalesce(NEW.input_tokens,0), output_tokens=output_tokens+coalesce(NEW.output_tokens,0),
    cache_read_tokens=cache_read_tokens+coalesce(NEW.cache_read_tokens,0), cache_write_tokens=cache_write_tokens+coalesce(NEW.cache_write_tokens,0),
    reasoning_tokens=reasoning_tokens+coalesce(NEW.reasoning_tokens,0),
    cost_micros=cost_micros+coalesce(NEW.cost_micros,0), unknown_cost=unknown_cost-(NEW.cost_micros IS NOT NULL),
    search_uses=search_uses+coalesce(NEW.search_uses,0), search_cost_micros=search_cost_micros+coalesce(NEW.search_cost_micros,0),
    unknown_search=unknown_search-(NEW.search_requested=1 AND NEW.search_uses IS NOT NULL),
    unknown_search_cost=unknown_search_cost-(NEW.search_requested=1 AND NEW.search_cost_micros IS NOT NULL)
  WHERE account_id=NEW.account_id AND day=NEW.started_ms / 86400000 * 86400000 AND model=NEW.model
    AND api=NEW.api AND device=coalesce(NEW.device_id,'') AND source=NEW.source
    AND api_key=coalesce(NEW.api_key_id,'');
END;
