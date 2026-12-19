-- Aggregate by calendar day and schema-controlled dimensions only. This
-- table has no account, session, device, IP address or request identifier.
CREATE TABLE product_events (
  day INTEGER NOT NULL,
  dimension TEXT NOT NULL,
  samples INTEGER NOT NULL,
  total INTEGER NOT NULL,
  duration_ms INTEGER NOT NULL,
  PRIMARY KEY(day, dimension)
) STRICT;
