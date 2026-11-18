-- Z-E17-001 (Sync v2, Design §1 "Capacity"): widen every 32-bit ID column and
-- its sequence to 64 bits, so IDs fit the code's 64-bit `Id` and the hub's
-- shared counter. SQLite integers are already 64-bit (placeholder there).
--
-- Found from the catalog rather than listed, so tables that exist only on some
-- databases (production still has the legacy tracker_entry) are covered too.
-- Each table is rewritten once, with all of its ID columns in one statement.
-- Foreign keys between bigint and integer stay valid during the change.

DO $$
DECLARE
    t record;
BEGIN
    FOR t IN
        SELECT c.table_name,
               string_agg(format('ALTER COLUMN %I TYPE bigint', c.column_name), ', '
                          ORDER BY c.column_name) AS alters
        FROM information_schema.columns c
        JOIN information_schema.tables tb
          ON tb.table_schema = c.table_schema AND tb.table_name = c.table_name
        WHERE c.table_schema = current_schema()
          AND tb.table_type = 'BASE TABLE'
          AND c.data_type = 'integer'
          AND c.column_name LIKE '%\_id' ESCAPE '\'
          AND c.table_name <> '_sqlx_migrations'
        GROUP BY c.table_name
        ORDER BY c.table_name
    LOOP
        EXECUTE format('ALTER TABLE %I %s', t.table_name, t.alters);
    END LOOP;

    FOR t IN
        SELECT sequencename
        FROM pg_sequences
        WHERE schemaname = current_schema() AND data_type = 'integer'::regtype
    LOOP
        EXECUTE format('ALTER SEQUENCE %I AS bigint', t.sequencename);
    END LOOP;
END $$;

-- The archive-count helper took 32-bit IDs; replace it with a 64-bit one.
DROP FUNCTION item_type_count_shift_archived(integer, integer);
CREATE FUNCTION item_type_count_shift_archived(target_item bigint, delta integer) RETURNS void
LANGUAGE sql AS $$
    UPDATE item_type_count SET archived_count = archived_count + delta
    WHERE account_id = (SELECT account_id FROM item WHERE item_id = target_item)
      AND type_id IN (SELECT type_id FROM item_item_type_link WHERE item_id = target_item);
$$;
