-- Sync v2, Z-E17-002: revisions and soft deletes.
--
-- Every write to a synced table now goes through a change set that records
-- one revision per field changed (Design §3). Deletes become a `deleted`
-- marker (epoch seconds; NULL while live). Rows hidden behind a deleted item
-- (attributes, comments, blocks, statistics) get no marker of their own.
-- ON DELETE CASCADE only runs when deleted rows are purged later.

ALTER TABLE item            ADD COLUMN deleted bigint;
ALTER TABLE comment         ADD COLUMN deleted bigint;
ALTER TABLE time_block      ADD COLUMN deleted bigint;
ALTER TABLE statistic_entry ADD COLUMN deleted bigint;
ALTER TABLE repeat_entry    ADD COLUMN deleted bigint;
ALTER TABLE item_type       ADD COLUMN deleted bigint;
ALTER TABLE attribute_kind  ADD COLUMN deleted bigint;
ALTER TABLE rule            ADD COLUMN deleted bigint;

-- One row per field changed. `tbl`/`row_id` name the synced row; `field` is a
-- column, `attr:<key>`, `types`, `kinds`, `created` or `deleted`. Values are
-- JSON text; NULL means empty (before a create, after a removal).
-- `session_open` is true while later saves of the same field by the same user
-- and device may still fold into this revision (R8).
CREATE TABLE revision (
    revision_id   bigserial PRIMARY KEY,
    change_set_id bigint NOT NULL,
    scope_id      bigint NOT NULL REFERENCES scope(scope_id) ON DELETE CASCADE,
    tbl           text NOT NULL,
    row_id        bigint NOT NULL,
    field         text NOT NULL,
    value_before  text,
    value_after   text,
    account_id    bigint REFERENCES account(account_id) ON DELETE SET NULL,
    device        text,
    rule_id       bigint,
    edited_at     bigint NOT NULL,
    base_seq      bigint,
    hub_seq       bigint,
    state         text NOT NULL DEFAULT 'pending'
                  CHECK (state IN ('pending', 'accepted', 'rejected', 'lost')),
    session_open  boolean NOT NULL DEFAULT true
);

CREATE SEQUENCE revision_change_set_seq AS bigint;

CREATE INDEX idx_revision_row ON revision (tbl, row_id, field, revision_id);
CREATE INDEX idx_revision_change_set ON revision (change_set_id);
CREATE INDEX idx_revision_account_time ON revision (account_id, edited_at);
CREATE INDEX idx_revision_open ON revision (account_id, tbl, row_id) WHERE session_open;

-- Soft-deleting an item takes its types out of the counts, restoring puts
-- them back. A purge of an already deleted item must not count it twice.
DROP TRIGGER trg_type_count_item_delete ON item;
CREATE TRIGGER trg_type_count_item_delete BEFORE DELETE ON item
    FOR EACH ROW WHEN (OLD.deleted IS NULL)
    EXECUTE FUNCTION item_type_count_item_delete();

CREATE FUNCTION item_type_count_item_soft_delete() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    delta integer := CASE WHEN NEW.deleted IS NULL THEN 1 ELSE -1 END;
BEGIN
    UPDATE item_type_count SET
        total_count = total_count + delta,
        archived_count = archived_count + delta * (EXISTS (
            SELECT 1 FROM attribute a
            WHERE a.item_id = NEW.item_id AND a.key = 'Archived' AND a.value_int = 1))::int
    WHERE scope_id = NEW.scope_id
      AND type_id IN (SELECT type_id FROM item_item_type_link WHERE item_id = NEW.item_id);
    RETURN NULL;
END $$;

CREATE TRIGGER trg_type_count_item_soft_delete AFTER UPDATE OF deleted ON item
    FOR EACH ROW WHEN ((OLD.deleted IS NULL) IS DISTINCT FROM (NEW.deleted IS NULL))
    EXECUTE FUNCTION item_type_count_item_soft_delete();
