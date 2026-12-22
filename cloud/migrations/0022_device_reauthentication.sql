-- A paired device inherits the time of the owner's interactive login.
-- Neither approving the challenge nor polling establishes a fresh login.
ALTER TABLE pairing ADD COLUMN verified_at INTEGER;
ALTER TABLE devices ADD COLUMN verified_at INTEGER;
