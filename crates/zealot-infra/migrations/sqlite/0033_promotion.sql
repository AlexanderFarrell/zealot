-- Sync v2, Z-E17-008: promoting a replica to hub (Spec R19, S4).
--
-- `promoted_floor`: the new hub's first own ID. IDs below it were issued by
-- the dead hub, so a device re-pointing here may claim the ranges it held
-- there, and its offline creations push.
-- `promoted_seq`: the scope's sequence the promoted copy had pulled to. A
-- device that pulled further from the dead hub re-sends what it pulled past
-- this; the new hub numbers its own revisions from far above it.
ALTER TABLE id_counter ADD COLUMN promoted_floor BIGINT;
ALTER TABLE scope ADD COLUMN promoted_seq BIGINT;
