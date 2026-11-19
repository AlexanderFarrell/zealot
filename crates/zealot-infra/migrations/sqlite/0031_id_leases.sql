-- Z-E17-005 (Sync v2, Design §1 and §4): one ID counter, ID leases, and the
-- hub's sequence per scope.
--
-- Every synced table takes its IDs from one counter, so an ID names the same
-- row on every copy. The hub's counter is unbounded (end_id NULL) and it
-- hands out leases of 10,000 IDs to devices. A replica's counter runs inside
-- its active lease and moves to the next queued one when it's used up; with
-- none left, inserts fail until the hub gives it another.
--
-- An insert takes its ID with the subquery
--     (SELECT next_id FROM id_counter WHERE end_id IS NULL OR next_id < end_id)
-- and a trigger moves the counter past it. An insert without an ID is
-- refused: SQLite would give it max + 1, which can belong to another
-- device's lease. Migrations that add rows to these tables (system types and
-- kinds) take IDs the same way.

CREATE TABLE id_counter (
    id      INTEGER PRIMARY KEY CHECK (id = 1),
    role    TEXT    NOT NULL DEFAULT 'hub' CHECK (role IN ('hub', 'replica')),
    next_id INTEGER NOT NULL,
    end_id  INTEGER
);

-- The counter starts above every ID in use, in any synced table.
INSERT INTO id_counter (id, next_id) SELECT 1, MAX(m) + 1 FROM (
    SELECT COALESCE(MAX(item_id), 0) AS m FROM item
    UNION ALL SELECT COALESCE(MAX(comment_id), 0) FROM comment
    UNION ALL SELECT COALESCE(MAX(block_id), 0) FROM time_block
    UNION ALL SELECT COALESCE(MAX(statistic_entry_id), 0) FROM statistic_entry
    UNION ALL SELECT COALESCE(MAX(repeat_id), 0) FROM repeat_entry
    UNION ALL SELECT COALESCE(MAX(type_id), 0) FROM item_type
    UNION ALL SELECT COALESCE(MAX(kind_id), 0) FROM attribute_kind
    UNION ALL SELECT COALESCE(MAX(rule_id), 0) FROM rule);

-- On the hub: leases it issued (state issued), each to one user's device.
-- On a replica: leases it received (queued, then active, then used).
-- IDs run from start_id up to, not including, end_id.
CREATE TABLE id_lease (
    lease_id   INTEGER PRIMARY KEY,
    start_id   INTEGER NOT NULL,
    end_id     INTEGER NOT NULL,
    account_id INTEGER REFERENCES account(account_id) ON DELETE SET NULL,
    device     TEXT,
    state      TEXT    NOT NULL CHECK (state IN ('issued', 'queued', 'active', 'used')),
    issued_at  INTEGER NOT NULL DEFAULT (strftime('%s', 'now')),
    CHECK (start_id < end_id)
);
CREATE INDEX idx_id_lease_state ON id_lease (state, start_id);

-- A replica whose active lease is used up moves to the next queued one.
CREATE TRIGGER trg_id_counter_next_lease AFTER UPDATE OF next_id ON id_counter
WHEN NEW.end_id IS NOT NULL AND NEW.next_id >= NEW.end_id
     AND EXISTS (SELECT 1 FROM id_lease WHERE state = 'queued')
BEGIN
    UPDATE id_lease SET state = 'used' WHERE state = 'active';
    UPDATE id_lease SET state = 'active'
        WHERE lease_id = (SELECT lease_id FROM id_lease WHERE state = 'queued' ORDER BY start_id LIMIT 1);
    UPDATE id_counter SET
        next_id = (SELECT start_id FROM id_lease WHERE state = 'active'),
        end_id  = (SELECT end_id FROM id_lease WHERE state = 'active');
END;


CREATE TRIGGER trg_item_id_required BEFORE INSERT ON item
WHEN NEW.item_id IS NULL OR NEW.item_id < 0
BEGIN
    SELECT RAISE(ABORT, 'ID lease used up: the hub must issue a new one')
    WHERE (SELECT role FROM id_counter) = 'replica';
    SELECT RAISE(ABORT, 'item.item_id must be taken from id_counter');
END;
CREATE TRIGGER trg_item_id_counter AFTER INSERT ON item
WHEN NEW.item_id >= (SELECT next_id FROM id_counter)
     AND ((SELECT end_id FROM id_counter) IS NULL OR NEW.item_id < (SELECT end_id FROM id_counter))
BEGIN
    UPDATE id_counter SET next_id = NEW.item_id + 1;
END;

CREATE TRIGGER trg_comment_id_required BEFORE INSERT ON comment
WHEN NEW.comment_id IS NULL OR NEW.comment_id < 0
BEGIN
    SELECT RAISE(ABORT, 'ID lease used up: the hub must issue a new one')
    WHERE (SELECT role FROM id_counter) = 'replica';
    SELECT RAISE(ABORT, 'comment.comment_id must be taken from id_counter');
END;
CREATE TRIGGER trg_comment_id_counter AFTER INSERT ON comment
WHEN NEW.comment_id >= (SELECT next_id FROM id_counter)
     AND ((SELECT end_id FROM id_counter) IS NULL OR NEW.comment_id < (SELECT end_id FROM id_counter))
BEGIN
    UPDATE id_counter SET next_id = NEW.comment_id + 1;
END;

CREATE TRIGGER trg_time_block_id_required BEFORE INSERT ON time_block
WHEN NEW.block_id IS NULL OR NEW.block_id < 0
BEGIN
    SELECT RAISE(ABORT, 'ID lease used up: the hub must issue a new one')
    WHERE (SELECT role FROM id_counter) = 'replica';
    SELECT RAISE(ABORT, 'time_block.block_id must be taken from id_counter');
END;
CREATE TRIGGER trg_time_block_id_counter AFTER INSERT ON time_block
WHEN NEW.block_id >= (SELECT next_id FROM id_counter)
     AND ((SELECT end_id FROM id_counter) IS NULL OR NEW.block_id < (SELECT end_id FROM id_counter))
BEGIN
    UPDATE id_counter SET next_id = NEW.block_id + 1;
END;

CREATE TRIGGER trg_statistic_entry_id_required BEFORE INSERT ON statistic_entry
WHEN NEW.statistic_entry_id IS NULL OR NEW.statistic_entry_id < 0
BEGIN
    SELECT RAISE(ABORT, 'ID lease used up: the hub must issue a new one')
    WHERE (SELECT role FROM id_counter) = 'replica';
    SELECT RAISE(ABORT, 'statistic_entry.statistic_entry_id must be taken from id_counter');
END;
CREATE TRIGGER trg_statistic_entry_id_counter AFTER INSERT ON statistic_entry
WHEN NEW.statistic_entry_id >= (SELECT next_id FROM id_counter)
     AND ((SELECT end_id FROM id_counter) IS NULL OR NEW.statistic_entry_id < (SELECT end_id FROM id_counter))
BEGIN
    UPDATE id_counter SET next_id = NEW.statistic_entry_id + 1;
END;

CREATE TRIGGER trg_repeat_entry_id_required BEFORE INSERT ON repeat_entry
WHEN NEW.repeat_id IS NULL OR NEW.repeat_id < 0
BEGIN
    SELECT RAISE(ABORT, 'ID lease used up: the hub must issue a new one')
    WHERE (SELECT role FROM id_counter) = 'replica';
    SELECT RAISE(ABORT, 'repeat_entry.repeat_id must be taken from id_counter');
END;
CREATE TRIGGER trg_repeat_entry_id_counter AFTER INSERT ON repeat_entry
WHEN NEW.repeat_id >= (SELECT next_id FROM id_counter)
     AND ((SELECT end_id FROM id_counter) IS NULL OR NEW.repeat_id < (SELECT end_id FROM id_counter))
BEGIN
    UPDATE id_counter SET next_id = NEW.repeat_id + 1;
END;

CREATE TRIGGER trg_item_type_id_required BEFORE INSERT ON item_type
WHEN NEW.type_id IS NULL OR NEW.type_id < 0
BEGIN
    SELECT RAISE(ABORT, 'ID lease used up: the hub must issue a new one')
    WHERE (SELECT role FROM id_counter) = 'replica';
    SELECT RAISE(ABORT, 'item_type.type_id must be taken from id_counter');
END;
CREATE TRIGGER trg_item_type_id_counter AFTER INSERT ON item_type
WHEN NEW.type_id >= (SELECT next_id FROM id_counter)
     AND ((SELECT end_id FROM id_counter) IS NULL OR NEW.type_id < (SELECT end_id FROM id_counter))
BEGIN
    UPDATE id_counter SET next_id = NEW.type_id + 1;
END;

CREATE TRIGGER trg_attribute_kind_id_required BEFORE INSERT ON attribute_kind
WHEN NEW.kind_id IS NULL OR NEW.kind_id < 0
BEGIN
    SELECT RAISE(ABORT, 'ID lease used up: the hub must issue a new one')
    WHERE (SELECT role FROM id_counter) = 'replica';
    SELECT RAISE(ABORT, 'attribute_kind.kind_id must be taken from id_counter');
END;
CREATE TRIGGER trg_attribute_kind_id_counter AFTER INSERT ON attribute_kind
WHEN NEW.kind_id >= (SELECT next_id FROM id_counter)
     AND ((SELECT end_id FROM id_counter) IS NULL OR NEW.kind_id < (SELECT end_id FROM id_counter))
BEGIN
    UPDATE id_counter SET next_id = NEW.kind_id + 1;
END;

CREATE TRIGGER trg_rule_id_required BEFORE INSERT ON rule
WHEN NEW.rule_id IS NULL OR NEW.rule_id < 0
BEGIN
    SELECT RAISE(ABORT, 'ID lease used up: the hub must issue a new one')
    WHERE (SELECT role FROM id_counter) = 'replica';
    SELECT RAISE(ABORT, 'rule.rule_id must be taken from id_counter');
END;
CREATE TRIGGER trg_rule_id_counter AFTER INSERT ON rule
WHEN NEW.rule_id >= (SELECT next_id FROM id_counter)
     AND ((SELECT end_id FROM id_counter) IS NULL OR NEW.rule_id < (SELECT end_id FROM id_counter))
BEGIN
    UPDATE id_counter SET next_id = NEW.rule_id + 1;
END;

-- The hub numbers the revisions it accepts, per scope, with no gaps: seq is
-- the last number given. On a replica, seq is the last hub number it pulled.
ALTER TABLE scope ADD COLUMN seq INTEGER NOT NULL DEFAULT 0;

-- This database is the hub, so what it already recorded is accepted.
UPDATE revision SET state = 'accepted', hub_seq = n.seq, base_seq = n.seq - 1
FROM (SELECT revision_id, ROW_NUMBER() OVER (PARTITION BY scope_id ORDER BY revision_id) AS seq
      FROM revision) AS n
WHERE n.revision_id = revision.revision_id;
UPDATE scope SET seq = COALESCE((SELECT MAX(hub_seq) FROM revision WHERE revision.scope_id = scope.scope_id), 0);

CREATE UNIQUE INDEX u_revision_hub_seq ON revision (scope_id, hub_seq) WHERE hub_seq IS NOT NULL;
