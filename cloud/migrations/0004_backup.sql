-- The sole pointer to a ciphertext object is published together with the
-- sequence check. An interrupted transfer cannot hide an earlier snapshot.
CREATE TABLE backup_parts (
  account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  vault TEXT NOT NULL,
  project TEXT NOT NULL,
  stream TEXT NOT NULL,
  seq INTEGER NOT NULL CHECK(seq >= 0),
  previous TEXT NOT NULL,
  tag TEXT NOT NULL,
  final INTEGER NOT NULL CHECK(final IN (0,1)),
  length INTEGER NOT NULL CHECK(length BETWEEN 1 AND 262144),
  object_key TEXT NOT NULL UNIQUE,
  created_ms INTEGER NOT NULL,
  PRIMARY KEY(account_id,stream,seq)
) STRICT;
CREATE INDEX backups_latest ON backup_parts(account_id,stream,final,seq);
CREATE INDEX backups_by_key ON backup_parts(account_id,vault);
