-- Z-E17-013 R8: which client made a change (`cli`, `tui`, `desktop`,
-- `mcp: <name>`, `web`), from the X-Zealot-Client header. NULL for writes
-- without one and for rules. It travels with the revision to the hub and
-- back; `device` stays the device of the key that pushed it.
ALTER TABLE revision ADD COLUMN client TEXT;
