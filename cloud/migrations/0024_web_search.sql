-- 联网搜索记账：请求记录分别保存搜索次数和金额，日汇总同步增加两列。
-- 历史请求没有搜索记录，回填为 0，原 token 费用不变。
ALTER TABLE model_requests ADD COLUMN search_requested INTEGER NOT NULL DEFAULT 0;
ALTER TABLE model_requests ADD COLUMN search_uses INTEGER;
ALTER TABLE model_requests ADD COLUMN search_cost_micros INTEGER;
UPDATE model_requests SET search_uses=0, search_cost_micros=0 WHERE search_requested=0;

-- 接口密钥单独开关，已有密钥默认关闭。
ALTER TABLE account_api_keys ADD COLUMN allow_web_search INTEGER NOT NULL DEFAULT 0
    CHECK (allow_web_search IN (0,1));

-- 账号级开关，默认不关闭。
ALTER TABLE console_preferences ADD COLUMN web_search_disabled INTEGER NOT NULL DEFAULT 0
    CHECK (web_search_disabled IN (0,1));

DROP TRIGGER model_requests_admission;
DROP TRIGGER model_requests_settlement;

CREATE TABLE model_usage_daily_next (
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
  search_uses INTEGER NOT NULL,
  search_cost_micros INTEGER NOT NULL,
  api_key TEXT NOT NULL,
  unknown_search INTEGER NOT NULL,
  PRIMARY KEY (account_id,day,model,api,device,source,api_key)
) STRICT;

INSERT INTO model_usage_daily_next
SELECT account_id,day,model,api,device,source,requests,succeeded,input_tokens,output_tokens,
       cache_read_tokens,cache_write_tokens,reasoning_tokens,cost_micros,unknown_cost,0,0,'',0
FROM model_usage_daily;
DROP TABLE model_usage_daily;
ALTER TABLE model_usage_daily_next RENAME TO model_usage_daily;
CREATE INDEX model_usage_expiry ON model_usage_daily(day);

CREATE TRIGGER model_requests_admission AFTER INSERT ON model_requests WHEN NEW.admitted=1
BEGIN
  INSERT INTO model_usage_daily VALUES (
    NEW.account_id, NEW.started_ms / 86400000 * 86400000, NEW.model, NEW.api, coalesce(NEW.device_id,''), NEW.source,
    1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, coalesce(NEW.api_key_id,''), NEW.search_requested
  ) ON CONFLICT(account_id,day,model,api,device,source,api_key) DO UPDATE SET
    requests=requests+1, unknown_cost=unknown_cost+1, unknown_search=unknown_search+NEW.search_requested;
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
    unknown_search=unknown_search-(NEW.search_requested=1 AND NEW.search_uses IS NOT NULL)
  WHERE account_id=NEW.account_id AND day=NEW.started_ms / 86400000 * 86400000 AND model=NEW.model
    AND api=NEW.api AND device=coalesce(NEW.device_id,'') AND source=NEW.source
    AND api_key=coalesce(NEW.api_key_id,'');
END;
