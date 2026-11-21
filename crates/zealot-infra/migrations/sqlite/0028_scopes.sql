-- Z-E17-001 (Sync v2, Design §2 and §9 step 1): users and scopes.
--
-- An account is a user, of kind person, agent or rules. A scope is a notebook
-- that owns rows; scope_member gives a user one role in it. Every table that
-- carried account_id gets scope_id; account_id stays as the row's creator.
-- Fields, comments, repeat entries and links of an item take the item's scope.
-- System types and kinds (account_id null) stay unscoped.
--
-- SQLite can't add a NOT NULL foreign-key column or drop a table constraint
-- without rebuilding the table, so NOT NULL is enforced by triggers, and the
-- old per-account unique constraints stay beside the new per-scope ones. They
-- only bite once one user creates rows in two scopes (join, Z-E17-008).

ALTER TABLE account ADD COLUMN kind TEXT NOT NULL DEFAULT 'person'
    CHECK (kind IN ('person', 'agent', 'rules'));

CREATE TABLE scope (
    scope_id   INTEGER PRIMARY KEY,
    name       TEXT    NOT NULL,
    created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now'))
);

CREATE TABLE scope_member (
    scope_id   INTEGER NOT NULL REFERENCES scope(scope_id) ON DELETE CASCADE,
    account_id INTEGER NOT NULL REFERENCES account(account_id) ON DELETE CASCADE,
    role       TEXT    NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    PRIMARY KEY (scope_id, account_id)
) WITHOUT ROWID;
CREATE INDEX idx_scope_member_account ON scope_member (account_id, scope_id);

-- Every person gets a home scope named after them, which they own. Existing
-- accounts reuse their account_id as the scope_id, so the backfill is a copy.
INSERT INTO scope (scope_id, name) SELECT account_id, username FROM account ORDER BY account_id;
INSERT INTO scope_member (scope_id, account_id, role)
    SELECT account_id, account_id, 'owner' FROM account;

-- New person accounts get theirs here, on every path that creates an account.
-- Agents and the rules user join an existing scope instead (Z-E17-004).
CREATE TRIGGER trg_account_home_scope AFTER INSERT ON account
WHEN NEW.kind = 'person'
BEGIN
    INSERT INTO scope (name) VALUES (NEW.username);
    INSERT INTO scope_member (scope_id, account_id, role)
        VALUES (last_insert_rowid(), NEW.account_id, 'owner');
END;

-- scope_id on the six tables that carry account_id, filled from the owner's
-- home scope.
ALTER TABLE item            ADD COLUMN scope_id INTEGER REFERENCES scope(scope_id) ON DELETE CASCADE;
ALTER TABLE attribute_kind  ADD COLUMN scope_id INTEGER REFERENCES scope(scope_id) ON DELETE CASCADE;
ALTER TABLE item_type       ADD COLUMN scope_id INTEGER REFERENCES scope(scope_id) ON DELETE CASCADE;
ALTER TABLE rule            ADD COLUMN scope_id INTEGER REFERENCES scope(scope_id) ON DELETE CASCADE;
ALTER TABLE time_block      ADD COLUMN scope_id INTEGER REFERENCES scope(scope_id) ON DELETE CASCADE;
ALTER TABLE statistic_entry ADD COLUMN scope_id INTEGER REFERENCES scope(scope_id) ON DELETE CASCADE;

UPDATE item           SET scope_id = account_id;
UPDATE attribute_kind SET scope_id = account_id WHERE account_id IS NOT NULL;
UPDATE item_type      SET scope_id = account_id WHERE account_id IS NOT NULL;
UPDATE rule           SET scope_id = account_id;
-- Blocks and entries belong to their item, so they take the item's scope.
UPDATE time_block      SET scope_id = (SELECT scope_id FROM item WHERE item_id = time_block.item_id);
UPDATE statistic_entry SET scope_id = (SELECT scope_id FROM item WHERE item_id = statistic_entry.item_id);

-- A row inserted without scope_id gets one, the way a column default would:
-- the creator's home scope, or for blocks and statistics their item's scope.
-- The repos always set it; this covers raw inserts. Then NOT NULL holds for the
-- scoped tables, and system kinds and types (no creator) stay unscoped.

CREATE TRIGGER trg_item_scope_default AFTER INSERT ON item WHEN NEW.scope_id IS NULL
BEGIN
    UPDATE item SET scope_id = (SELECT scope_id FROM scope_member WHERE account_id = NEW.account_id AND role = 'owner' ORDER BY scope_id LIMIT 1) WHERE item_id = NEW.item_id;
    SELECT RAISE(ABORT, 'NOT NULL constraint failed: item.scope_id')
    WHERE (SELECT scope_id FROM item WHERE item_id = NEW.item_id) IS NULL;
END;

CREATE TRIGGER trg_rule_scope_default AFTER INSERT ON rule WHEN NEW.scope_id IS NULL
BEGIN
    UPDATE rule SET scope_id = (SELECT scope_id FROM scope_member WHERE account_id = NEW.account_id AND role = 'owner' ORDER BY scope_id LIMIT 1) WHERE rule_id = NEW.rule_id;
    SELECT RAISE(ABORT, 'NOT NULL constraint failed: rule.scope_id')
    WHERE (SELECT scope_id FROM rule WHERE rule_id = NEW.rule_id) IS NULL;
END;

CREATE TRIGGER trg_time_block_scope_default AFTER INSERT ON time_block WHEN NEW.scope_id IS NULL
BEGIN
    UPDATE time_block SET scope_id = (SELECT scope_id FROM item WHERE item_id = NEW.item_id) WHERE block_id = NEW.block_id;
    SELECT RAISE(ABORT, 'NOT NULL constraint failed: time_block.scope_id')
    WHERE (SELECT scope_id FROM time_block WHERE block_id = NEW.block_id) IS NULL;
END;

CREATE TRIGGER trg_statistic_entry_scope_default AFTER INSERT ON statistic_entry WHEN NEW.scope_id IS NULL
BEGIN
    UPDATE statistic_entry SET scope_id = (SELECT scope_id FROM item WHERE item_id = NEW.item_id) WHERE statistic_entry_id = NEW.statistic_entry_id;
    SELECT RAISE(ABORT, 'NOT NULL constraint failed: statistic_entry.scope_id')
    WHERE (SELECT scope_id FROM statistic_entry WHERE statistic_entry_id = NEW.statistic_entry_id) IS NULL;
END;

CREATE TRIGGER trg_attribute_kind_scope_default AFTER INSERT ON attribute_kind WHEN NEW.scope_id IS NULL AND NEW.account_id IS NOT NULL
BEGIN
    UPDATE attribute_kind SET scope_id = (SELECT scope_id FROM scope_member WHERE account_id = NEW.account_id AND role = 'owner' ORDER BY scope_id LIMIT 1) WHERE kind_id = NEW.kind_id;
END;

CREATE TRIGGER trg_item_type_scope_default AFTER INSERT ON item_type WHEN NEW.scope_id IS NULL AND NEW.account_id IS NOT NULL
BEGIN
    UPDATE item_type SET scope_id = (SELECT scope_id FROM scope_member WHERE account_id = NEW.account_id AND role = 'owner' ORDER BY scope_id LIMIT 1) WHERE type_id = NEW.type_id;
END;

CREATE TRIGGER trg_item_scope_required BEFORE UPDATE OF scope_id ON item WHEN NEW.scope_id IS NULL
BEGIN SELECT RAISE(ABORT, 'NOT NULL constraint failed: item.scope_id'); END;

CREATE TRIGGER trg_rule_scope_required BEFORE UPDATE OF scope_id ON rule WHEN NEW.scope_id IS NULL
BEGIN SELECT RAISE(ABORT, 'NOT NULL constraint failed: rule.scope_id'); END;

CREATE TRIGGER trg_time_block_scope_required BEFORE UPDATE OF scope_id ON time_block WHEN NEW.scope_id IS NULL
BEGIN SELECT RAISE(ABORT, 'NOT NULL constraint failed: time_block.scope_id'); END;

CREATE TRIGGER trg_statistic_entry_scope_required BEFORE UPDATE OF scope_id ON statistic_entry WHEN NEW.scope_id IS NULL
BEGIN SELECT RAISE(ABORT, 'NOT NULL constraint failed: statistic_entry.scope_id'); END;

CREATE TRIGGER trg_attribute_kind_scope_matches_account BEFORE UPDATE OF scope_id, account_id ON attribute_kind
WHEN (NEW.scope_id IS NULL) != (NEW.account_id IS NULL)
BEGIN SELECT RAISE(ABORT, 'CHECK constraint failed: attribute_kind scope_id and account_id'); END;

CREATE TRIGGER trg_item_type_scope_matches_account BEFORE UPDATE OF scope_id, account_id ON item_type
WHEN (NEW.scope_id IS NULL) != (NEW.account_id IS NULL)
BEGIN SELECT RAISE(ABORT, 'CHECK constraint failed: item_type scope_id and account_id'); END;

-- Names are unique per scope.
CREATE UNIQUE INDEX u_scope_key  ON attribute_kind (scope_id, key);
CREATE UNIQUE INDEX u_name_scope ON item_type (name, scope_id);

-- Indexes that served account_id filters now serve scope_id filters.
CREATE INDEX idx_item_scope_title      ON item (scope_id, title);
CREATE INDEX idx_rule_scope            ON rule (scope_id);
CREATE INDEX idx_time_block_date_scope ON time_block (scope_id, date);
CREATE INDEX idx_statistic_entry_scope_item_time
    ON statistic_entry (scope_id, item_id, occurred_at DESC, statistic_entry_id DESC);
DROP INDEX IF EXISTS idx_item_account_title;
DROP INDEX IF EXISTS idx_rule_account;
DROP INDEX IF EXISTS idx_time_block_date_account;
DROP INDEX IF EXISTS idx_statistic_entry_item_time;

-- Type counts (Z224) are per scope. Same triggers as 0022, keyed by scope_id.
DROP TRIGGER trg_type_count_link_insert;
DROP TRIGGER trg_type_count_link_delete;
DROP TRIGGER trg_type_count_item_delete;
DROP TRIGGER trg_type_count_archive_insert;
DROP TRIGGER trg_type_count_archive_update;
DROP TRIGGER trg_type_count_archive_delete;
DROP TABLE item_type_count;

CREATE TABLE item_type_count (
    scope_id       INTEGER NOT NULL REFERENCES scope(scope_id) ON DELETE CASCADE,
    type_id        INTEGER NOT NULL REFERENCES item_type(type_id) ON DELETE CASCADE,
    total_count    INTEGER NOT NULL DEFAULT 0,
    archived_count INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (scope_id, type_id)
) WITHOUT ROWID;

INSERT INTO item_type_count (scope_id, type_id, total_count, archived_count)
SELECT i.scope_id, l.type_id, COUNT(*), COUNT(a.item_id)
FROM item_item_type_link l
JOIN item i ON i.item_id = l.item_id
LEFT JOIN attribute a ON a.item_id = i.item_id AND a.key = 'Archived' AND a.value_int = 1
GROUP BY i.scope_id, l.type_id;

CREATE TRIGGER trg_type_count_link_insert AFTER INSERT ON item_item_type_link
BEGIN
    INSERT INTO item_type_count (scope_id, type_id, total_count, archived_count)
    SELECT i.scope_id, NEW.type_id, 1,
           EXISTS (SELECT 1 FROM attribute a
                   WHERE a.item_id = i.item_id AND a.key = 'Archived' AND a.value_int = 1)
    FROM item i WHERE i.item_id = NEW.item_id
    ON CONFLICT (scope_id, type_id) DO UPDATE SET
        total_count = total_count + 1,
        archived_count = archived_count + excluded.archived_count;
END;

-- No-op while the item itself is being deleted: trg_type_count_item_delete has
-- already taken its links out of the counts, and the item row is gone by then.
CREATE TRIGGER trg_type_count_link_delete AFTER DELETE ON item_item_type_link
BEGIN
    UPDATE item_type_count SET
        total_count = total_count - 1,
        archived_count = archived_count - EXISTS (
            SELECT 1 FROM attribute a
            WHERE a.item_id = OLD.item_id AND a.key = 'Archived' AND a.value_int = 1)
    WHERE type_id = OLD.type_id
      AND scope_id = (SELECT scope_id FROM item WHERE item_id = OLD.item_id);
END;

CREATE TRIGGER trg_type_count_item_delete BEFORE DELETE ON item
BEGIN
    UPDATE item_type_count SET
        total_count = total_count - 1,
        archived_count = archived_count - EXISTS (
            SELECT 1 FROM attribute a
            WHERE a.item_id = OLD.item_id AND a.key = 'Archived' AND a.value_int = 1)
    WHERE scope_id = OLD.scope_id
      AND type_id IN (SELECT type_id FROM item_item_type_link WHERE item_id = OLD.item_id);
END;

CREATE TRIGGER trg_type_count_archive_insert AFTER INSERT ON attribute
WHEN NEW.key = 'Archived' AND NEW.value_int = 1
BEGIN
    UPDATE item_type_count SET archived_count = archived_count + 1
    WHERE scope_id = (SELECT scope_id FROM item WHERE item_id = NEW.item_id)
      AND type_id IN (SELECT type_id FROM item_item_type_link WHERE item_id = NEW.item_id);
END;

CREATE TRIGGER trg_type_count_archive_update AFTER UPDATE ON attribute
WHEN (OLD.key = 'Archived' AND COALESCE(OLD.value_int, 0) = 1)
  != (NEW.key = 'Archived' AND COALESCE(NEW.value_int, 0) = 1)
BEGIN
    UPDATE item_type_count SET
        archived_count = archived_count
            + (NEW.key = 'Archived' AND COALESCE(NEW.value_int, 0) = 1)
            - (OLD.key = 'Archived' AND COALESCE(OLD.value_int, 0) = 1)
    WHERE scope_id = (SELECT scope_id FROM item WHERE item_id = NEW.item_id)
      AND type_id IN (SELECT type_id FROM item_item_type_link WHERE item_id = NEW.item_id);
END;

CREATE TRIGGER trg_type_count_archive_delete AFTER DELETE ON attribute
WHEN OLD.key = 'Archived' AND OLD.value_int = 1
BEGIN
    UPDATE item_type_count SET archived_count = archived_count - 1
    WHERE scope_id = (SELECT scope_id FROM item WHERE item_id = OLD.item_id)
      AND type_id IN (SELECT type_id FROM item_item_type_link WHERE item_id = OLD.item_id);
END;
