-- Z-E17-005 (Sync v2, Design §1 and §4): one ID counter, ID leases, and the
-- hub's sequence per scope.
--
-- Every synced table takes its IDs from one counter, so an ID names the same
-- row on every copy. The hub's counter is unbounded (end_id NULL) and it
-- hands out leases of 10,000 IDs to devices. A replica's counter runs inside
-- its active lease and moves to the next queued one when it's used up; with
-- none left, inserts fail until the hub gives it another.
--
-- zealot_next_id() is the default of every synced table's ID, so inserts
-- that leave the ID out take it from the counter. The counter row stays
-- locked until the inserting transaction ends, which serializes inserts on a
-- hub; a personal hub doesn't notice. A row inserted with an explicit ID
-- above the counter moves the counter past it.

CREATE TABLE id_counter (
    id      integer PRIMARY KEY CHECK (id = 1),
    role    text    NOT NULL DEFAULT 'hub' CHECK (role IN ('hub', 'replica')),
    next_id bigint  NOT NULL,
    end_id  bigint
);

-- The counter starts above every ID in use, in any synced table.
INSERT INTO id_counter (id, next_id) SELECT 1, MAX(m) + 1 FROM (
    SELECT COALESCE(MAX(item_id), 0) FROM item
    UNION ALL SELECT COALESCE(MAX(comment_id), 0) FROM comment
    UNION ALL SELECT COALESCE(MAX(block_id), 0) FROM time_block
    UNION ALL SELECT COALESCE(MAX(statistic_entry_id), 0) FROM statistic_entry
    UNION ALL SELECT COALESCE(MAX(repeat_id), 0) FROM repeat_entry
    UNION ALL SELECT COALESCE(MAX(type_id), 0) FROM item_type
    UNION ALL SELECT COALESCE(MAX(kind_id), 0) FROM attribute_kind
    UNION ALL SELECT COALESCE(MAX(rule_id), 0) FROM rule) AS ids(m);

-- On the hub: leases it issued (state issued), each to one user's device.
-- On a replica: leases it received (queued, then active, then used).
-- IDs run from start_id up to, not including, end_id.
CREATE TABLE id_lease (
    lease_id   bigserial PRIMARY KEY,
    start_id   bigint NOT NULL,
    end_id     bigint NOT NULL,
    account_id bigint REFERENCES account(account_id) ON DELETE SET NULL,
    device     text,
    state      text   NOT NULL CHECK (state IN ('issued', 'queued', 'active', 'used')),
    issued_at  bigint NOT NULL DEFAULT (extract(epoch FROM now())::bigint),
    CHECK (start_id < end_id)
);
CREATE INDEX idx_id_lease_state ON id_lease (state, start_id);

CREATE FUNCTION zealot_next_id() RETURNS bigint LANGUAGE plpgsql AS $$
DECLARE
    taken bigint;
    lease id_lease%ROWTYPE;
BEGIN
    UPDATE id_counter SET next_id = next_id + 1
    WHERE id = 1 AND (end_id IS NULL OR next_id < end_id)
    RETURNING next_id - 1 INTO taken;
    IF taken IS NOT NULL THEN
        RETURN taken;
    END IF;
    -- A replica whose active lease is used up moves to the next queued one.
    SELECT * INTO lease FROM id_lease WHERE state = 'queued' ORDER BY start_id LIMIT 1 FOR UPDATE;
    IF NOT FOUND THEN
        RAISE EXCEPTION 'ID lease used up: the hub must issue a new one';
    END IF;
    UPDATE id_lease SET state = 'used' WHERE state = 'active';
    UPDATE id_lease SET state = 'active' WHERE lease_id = lease.lease_id;
    UPDATE id_counter SET next_id = lease.start_id + 1, end_id = lease.end_id WHERE id = 1;
    RETURN lease.start_id;
END $$;

-- An explicit ID inside the counter's current range moves the counter past it.
CREATE FUNCTION zealot_id_counter_bump() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    new_id bigint := (to_jsonb(NEW) ->> TG_ARGV[0])::bigint;
BEGIN
    UPDATE id_counter SET next_id = new_id + 1
    WHERE id = 1 AND new_id >= next_id AND (end_id IS NULL OR new_id < end_id);
    RETURN NULL;
END $$;

ALTER TABLE item ALTER COLUMN item_id SET DEFAULT zealot_next_id();
CREATE TRIGGER trg_item_id_counter AFTER INSERT ON item
    FOR EACH ROW EXECUTE FUNCTION zealot_id_counter_bump('item_id');
ALTER TABLE comment ALTER COLUMN comment_id SET DEFAULT zealot_next_id();
CREATE TRIGGER trg_comment_id_counter AFTER INSERT ON comment
    FOR EACH ROW EXECUTE FUNCTION zealot_id_counter_bump('comment_id');
ALTER TABLE time_block ALTER COLUMN block_id SET DEFAULT zealot_next_id();
CREATE TRIGGER trg_time_block_id_counter AFTER INSERT ON time_block
    FOR EACH ROW EXECUTE FUNCTION zealot_id_counter_bump('block_id');
ALTER TABLE statistic_entry ALTER COLUMN statistic_entry_id SET DEFAULT zealot_next_id();
CREATE TRIGGER trg_statistic_entry_id_counter AFTER INSERT ON statistic_entry
    FOR EACH ROW EXECUTE FUNCTION zealot_id_counter_bump('statistic_entry_id');
ALTER TABLE repeat_entry ALTER COLUMN repeat_id SET DEFAULT zealot_next_id();
CREATE TRIGGER trg_repeat_entry_id_counter AFTER INSERT ON repeat_entry
    FOR EACH ROW EXECUTE FUNCTION zealot_id_counter_bump('repeat_id');
ALTER TABLE item_type ALTER COLUMN type_id SET DEFAULT zealot_next_id();
CREATE TRIGGER trg_item_type_id_counter AFTER INSERT ON item_type
    FOR EACH ROW EXECUTE FUNCTION zealot_id_counter_bump('type_id');
ALTER TABLE attribute_kind ALTER COLUMN kind_id SET DEFAULT zealot_next_id();
CREATE TRIGGER trg_attribute_kind_id_counter AFTER INSERT ON attribute_kind
    FOR EACH ROW EXECUTE FUNCTION zealot_id_counter_bump('kind_id');
ALTER TABLE rule ALTER COLUMN rule_id SET DEFAULT zealot_next_id();
CREATE TRIGGER trg_rule_id_counter AFTER INSERT ON rule
    FOR EACH ROW EXECUTE FUNCTION zealot_id_counter_bump('rule_id');

-- The hub numbers the revisions it accepts, per scope, with no gaps: seq is
-- the last number given. On a replica, seq is the last hub number it pulled.
ALTER TABLE scope ADD COLUMN seq bigint NOT NULL DEFAULT 0;

-- This database is the hub, so what it already recorded is accepted.
UPDATE revision SET state = 'accepted', hub_seq = n.seq, base_seq = n.seq - 1
FROM (SELECT revision_id, ROW_NUMBER() OVER (PARTITION BY scope_id ORDER BY revision_id) AS seq
      FROM revision) AS n
WHERE n.revision_id = revision.revision_id;
UPDATE scope SET seq = COALESCE((SELECT MAX(hub_seq) FROM revision WHERE revision.scope_id = scope.scope_id), 0);

CREATE UNIQUE INDEX u_revision_hub_seq ON revision (scope_id, hub_seq) WHERE hub_seq IS NOT NULL;
