-- Release is part of the bounded v2 dimension. This aggregate view keeps
-- daily totals independent of suppression of small breakdown cells.
CREATE VIEW product_daily_totals AS
SELECT day, json_extract(dimension,'$.event') AS event,
       sum(samples) AS samples, sum(total) AS total, sum(duration_ms) AS duration_ms
FROM product_events GROUP BY day,event;
