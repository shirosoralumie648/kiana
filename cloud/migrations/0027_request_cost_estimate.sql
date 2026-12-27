-- 按 token 计费的估算标记和缓存写入分桶。
-- cost_estimated=1 表示这次请求的 token 用量是按已收到的内容估算的，不是上游报告的观测值。
-- 日汇总不重建触发器：它仍按 cost_micros IS NULL 算 unknown_cost，估算行算已知，估算只在请求明细上标记。
ALTER TABLE model_requests ADD COLUMN cost_estimated INTEGER NOT NULL DEFAULT 0;
ALTER TABLE model_requests ADD COLUMN cache_write_5m_tokens INTEGER;
ALTER TABLE model_requests ADD COLUMN cache_write_1h_tokens INTEGER;
