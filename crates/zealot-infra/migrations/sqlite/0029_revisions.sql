-- Sync v2, Z-E17-002: revisions and soft deletes.
--
-- Every write to a synced table now goes through a change set that records
-- one revision per field changed (Design §3). Deletes become a `deleted`
-- marker (epoch seconds; NULL while live). Rows hidden behind a deleted item
-- (attributes, comments, blocks, statistics) get no marker of their own.
-- ON DELETE CASCADE only runs when deleted rows are purged later.

ALTER TABLE item            ADD COLUMN deleted INTEGER;
ALTER TABLE comment         ADD COLUMN deleted INTEGER;
ALTER TABLE time_block      ADD COLUMN deleted INTEGER;
ALTER TABLE statistic_entry ADD COLUMN deleted INTEGER;
ALTER TABLE repeat_entry    ADD COLUMN deleted INTEGER;
ALTER TABLE item_type       ADD COLUMN deleted INTEGER;
ALTER TABLE attribute_kind  ADD COLUMN deleted INTEGER;
ALTER TABLE rule            ADD COLUMN deleted INTEGER;

-- One row per field changed. `tbl`/`row_id` name the synced row; `field` is a
-- column, `attr:<key>`, `types`, `kinds`, `created` or `deleted`. Values are
-- JSON text; NULL means empty (before a create, after a removal).
-- `session_open` is 1 while later saves of the same field by the same user
-- and device may still fold into this revision (R8).
CREATE TABLE revision (
    revision_id   INTEGER PRIMARY KEY,
    change_set_id INTEGER NOT NULL,
    scope_id      INTEGER NOT NULL REFERENCES scope(scope_id) ON DELETE CASCADE,
    tbl           TEXT NOT NULL,
    row_id        INTEGER NOT NULL,
    field         TEXT NOT NULL,
    value_before  TEXT,
    value_after   TEXT,
    account_id    INTEGER REFERENCES account(account_id) ON DELETE SET NULL,
    device        TEXT,
    rule_id       INTEGER,
    edited_at     INTEGER NOT NULL,
    base_seq      INTEGER,
    hub_seq       INTEGER,
    state         TEXT NOT NULL DEFAULT 'pending'
                  CHECK (state IN ('pending', 'accepted', 'rejected', 'lost')),
    session_open  INTEGER NOT NULL DEFAULT 1
);

CREATE INDEX idx_revision_row ON revision (tbl, row_id, field, revision_id);
CREATE INDEX idx_revision_change_set ON revision (change_set_id);
CREATE INDEX idx_revision_account_time ON revision (account_id, edited_at);
CREATE INDEX idx_revision_open ON revision (account_id, tbl, row_id) WHERE session_open = 1;

-- Soft-deleting an item takes its types out of the counts, restoring puts
-- them back. A purge of an already deleted item must not count it twice.
DROP TRIGGER trg_type_count_item_delete;
CREATE TRIGGER trg_type_count_item_delete BEFORE DELETE ON item
WHEN OLD.deleted IS NULL
BEGIN
    UPDATE item_type_count SET
        total_count = total_count - 1,
        archived_count = archived_count - EXISTS (
            SELECT 1 FROM attribute a
            WHERE a.item_id = OLD.item_id AND a.key = 'Archived' AND a.value_int = 1)
    WHERE scope_id = OLD.scope_id
      AND type_id IN (SELECT type_id FROM item_item_type_link WHERE item_id = OLD.item_id);
END;

CREATE TRIGGER trg_type_count_item_soft_delete AFTER UPDATE OF deleted ON item
WHEN (OLD.deleted IS NULL) != (NEW.deleted IS NULL)
BEGIN
    UPDATE item_type_count SET
        total_count = total_count + CASE WHEN NEW.deleted IS NULL THEN 1 ELSE -1 END,
        archived_count = archived_count + CASE WHEN NEW.deleted IS NULL THEN 1 ELSE -1 END
            * EXISTS (SELECT 1 FROM attribute a
                      WHERE a.item_id = NEW.item_id AND a.key = 'Archived' AND a.value_int = 1)
    WHERE scope_id = NEW.scope_id
      AND type_id IN (SELECT type_id FROM item_item_type_link WHERE item_id = NEW.item_id);
END;
