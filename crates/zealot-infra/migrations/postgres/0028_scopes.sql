-- Z-E17-001 (Sync v2, Design §2 and §9 step 1): users and scopes.
--
-- An account is a user, of kind person, agent or rules. A scope is a notebook
-- that owns rows; scope_member gives a user one role in it. Every table that
-- carried account_id gets scope_id; account_id stays as the row's creator.
-- Fields, comments, repeat entries and links of an item take the item's scope.
-- System types and kinds (account_id null) stay unscoped.

ALTER TABLE account
    ADD COLUMN kind text NOT NULL DEFAULT 'person'
        CHECK (kind IN ('person', 'agent', 'rules'));

CREATE TABLE scope (
    scope_id   bigserial   PRIMARY KEY,
    name       text        NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE scope_member (
    scope_id   bigint NOT NULL REFERENCES scope(scope_id) ON DELETE CASCADE,
    account_id bigint NOT NULL REFERENCES account(account_id) ON DELETE CASCADE,
    role       text   NOT NULL CHECK (role IN ('owner', 'editor', 'viewer')),
    PRIMARY KEY (scope_id, account_id)
);
CREATE INDEX idx_scope_member_account ON scope_member (account_id, scope_id);

-- Every person gets a home scope named after them, which they own. Existing
-- accounts reuse their account_id as the scope_id, so the backfill is a copy.
INSERT INTO scope (scope_id, name) SELECT account_id, username FROM account ORDER BY account_id;
SELECT setval(pg_get_serial_sequence('scope', 'scope_id'),
              GREATEST((SELECT MAX(scope_id) FROM scope), 1),
              (SELECT MAX(scope_id) FROM scope) IS NOT NULL);
INSERT INTO scope_member (scope_id, account_id, role)
    SELECT account_id, account_id, 'owner' FROM account;

-- New person accounts get theirs here, on every path that creates an account.
-- Agents and the rules user join an existing scope instead (Z-E17-004).
CREATE FUNCTION account_home_scope() RETURNS trigger LANGUAGE plpgsql AS $$
DECLARE
    new_scope bigint;
BEGIN
    INSERT INTO scope (name) VALUES (NEW.username) RETURNING scope_id INTO new_scope;
    INSERT INTO scope_member (scope_id, account_id, role) VALUES (new_scope, NEW.account_id, 'owner');
    RETURN NULL;
END $$;
CREATE TRIGGER trg_account_home_scope AFTER INSERT ON account
    FOR EACH ROW WHEN (NEW.kind = 'person') EXECUTE FUNCTION account_home_scope();

-- scope_id on the six tables that carry account_id, filled from the owner's
-- home scope.
ALTER TABLE item            ADD COLUMN scope_id bigint REFERENCES scope(scope_id) ON DELETE CASCADE;
ALTER TABLE attribute_kind  ADD COLUMN scope_id bigint REFERENCES scope(scope_id) ON DELETE CASCADE;
ALTER TABLE item_type       ADD COLUMN scope_id bigint REFERENCES scope(scope_id) ON DELETE CASCADE;
ALTER TABLE rule            ADD COLUMN scope_id bigint REFERENCES scope(scope_id) ON DELETE CASCADE;
ALTER TABLE time_block      ADD COLUMN scope_id bigint REFERENCES scope(scope_id) ON DELETE CASCADE;
ALTER TABLE statistic_entry ADD COLUMN scope_id bigint REFERENCES scope(scope_id) ON DELETE CASCADE;

UPDATE item            SET scope_id = account_id;
UPDATE attribute_kind  SET scope_id = account_id WHERE account_id IS NOT NULL;
UPDATE item_type       SET scope_id = account_id WHERE account_id IS NOT NULL;
UPDATE rule            SET scope_id = account_id;
-- Blocks and entries belong to their item, so they take the item's scope.
UPDATE time_block b      SET scope_id = i.scope_id FROM item i WHERE i.item_id = b.item_id;
UPDATE statistic_entry s SET scope_id = i.scope_id FROM item i WHERE i.item_id = s.item_id;

-- A row inserted without scope_id gets one, the way a column default would:
-- the creator's home scope, or for blocks and statistics their item's scope.
-- The repos always set it; this covers raw inserts.
CREATE FUNCTION scope_default_from_account() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.scope_id IS NULL AND NEW.account_id IS NOT NULL THEN
        NEW.scope_id := (SELECT scope_id FROM scope_member
                         WHERE account_id = NEW.account_id AND role = 'owner'
                         ORDER BY scope_id LIMIT 1);
    END IF;
    RETURN NEW;
END $$;
CREATE FUNCTION scope_default_from_item() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.scope_id IS NULL THEN
        NEW.scope_id := (SELECT scope_id FROM item WHERE item_id = NEW.item_id);
    END IF;
    RETURN NEW;
END $$;
CREATE TRIGGER trg_item_scope_default BEFORE INSERT ON item
    FOR EACH ROW EXECUTE FUNCTION scope_default_from_account();
CREATE TRIGGER trg_attribute_kind_scope_default BEFORE INSERT ON attribute_kind
    FOR EACH ROW EXECUTE FUNCTION scope_default_from_account();
CREATE TRIGGER trg_item_type_scope_default BEFORE INSERT ON item_type
    FOR EACH ROW EXECUTE FUNCTION scope_default_from_account();
CREATE TRIGGER trg_rule_scope_default BEFORE INSERT ON rule
    FOR EACH ROW EXECUTE FUNCTION scope_default_from_account();
CREATE TRIGGER trg_time_block_scope_default BEFORE INSERT ON time_block
    FOR EACH ROW EXECUTE FUNCTION scope_default_from_item();
CREATE TRIGGER trg_statistic_entry_scope_default BEFORE INSERT ON statistic_entry
    FOR EACH ROW EXECUTE FUNCTION scope_default_from_item();

ALTER TABLE item            ALTER COLUMN scope_id SET NOT NULL;
ALTER TABLE rule            ALTER COLUMN scope_id SET NOT NULL;
ALTER TABLE time_block      ALTER COLUMN scope_id SET NOT NULL;
ALTER TABLE statistic_entry ALTER COLUMN scope_id SET NOT NULL;
ALTER TABLE attribute_kind  ADD CONSTRAINT c_scope_or_system
    CHECK ((scope_id IS NOT NULL AND NOT is_system) OR (is_system AND scope_id IS NULL));
ALTER TABLE item_type       ADD CONSTRAINT c_type_scope_matches_account
    CHECK ((scope_id IS NULL) = (account_id IS NULL));

-- Names are unique per scope now, not per creator.
ALTER TABLE attribute_kind DROP CONSTRAINT u_account_key;
ALTER TABLE attribute_kind ADD CONSTRAINT u_scope_key UNIQUE (scope_id, key);
ALTER TABLE item_type      DROP CONSTRAINT u_name_account;
ALTER TABLE item_type      ADD CONSTRAINT u_name_scope UNIQUE (name, scope_id);

-- Indexes that served account_id filters now serve scope_id filters.
CREATE INDEX idx_item_scope_title          ON item (scope_id, title);
CREATE INDEX idx_rule_scope                ON rule (scope_id);
CREATE INDEX idx_time_block_date_scope     ON time_block (scope_id, date);
CREATE INDEX idx_statistic_entry_scope_item_time
    ON statistic_entry (scope_id, item_id, occurred_at DESC, statistic_entry_id DESC);
DROP INDEX idx_item_account_title;
DROP INDEX idx_rule_account;
DROP INDEX idx_time_block_date_account;
DROP INDEX idx_statistic_entry_item_time;

-- Type counts (Z224) are per scope. Same triggers as 0022, keyed by scope_id.
DROP TRIGGER trg_type_count_link_insert ON item_item_type_link;
DROP TRIGGER trg_type_count_link_delete ON item_item_type_link;
DROP TRIGGER trg_type_count_item_delete ON item;
DROP TRIGGER trg_type_count_archive_insert ON attribute;
DROP TRIGGER trg_type_count_archive_update ON attribute;
DROP TRIGGER trg_type_count_archive_delete ON attribute;
DROP FUNCTION item_type_count_link_insert();
DROP FUNCTION item_type_count_link_delete();
DROP FUNCTION item_type_count_item_delete();
DROP FUNCTION item_type_count_archive_insert();
DROP FUNCTION item_type_count_archive_update();
DROP FUNCTION item_type_count_archive_delete();
DROP FUNCTION item_type_count_shift_archived(bigint, integer);
DROP TABLE item_type_count;

CREATE TABLE item_type_count (
    scope_id       BIGINT NOT NULL REFERENCES scope(scope_id) ON DELETE CASCADE,
    type_id        BIGINT NOT NULL REFERENCES item_type(type_id) ON DELETE CASCADE,
    total_count    BIGINT NOT NULL DEFAULT 0,
    archived_count BIGINT NOT NULL DEFAULT 0,
    PRIMARY KEY (scope_id, type_id)
);

INSERT INTO item_type_count (scope_id, type_id, total_count, archived_count)
SELECT i.scope_id, l.type_id, COUNT(*), COUNT(a.item_id)
FROM item_item_type_link l
JOIN item i ON i.item_id = l.item_id
LEFT JOIN attribute a ON a.item_id = i.item_id AND a.key = 'Archived' AND a.value_int = 1
GROUP BY i.scope_id, l.type_id;

CREATE FUNCTION item_type_count_link_insert() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    INSERT INTO item_type_count (scope_id, type_id, total_count, archived_count)
    SELECT i.scope_id, n.type_id, COUNT(*), COUNT(a.item_id)
    FROM new_links n
    JOIN item i ON i.item_id = n.item_id
    LEFT JOIN attribute a ON a.item_id = i.item_id AND a.key = 'Archived' AND a.value_int = 1
    GROUP BY i.scope_id, n.type_id
    ON CONFLICT (scope_id, type_id) DO UPDATE SET
        total_count = item_type_count.total_count + EXCLUDED.total_count,
        archived_count = item_type_count.archived_count + EXCLUDED.archived_count;
    RETURN NULL;
END $$;

CREATE FUNCTION item_type_count_link_delete() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE item_type_count c SET
        total_count = c.total_count - d.total,
        archived_count = c.archived_count - d.archived
    FROM (
        SELECT i.scope_id, o.type_id, COUNT(*) AS total, COUNT(a.item_id) AS archived
        FROM old_links o
        JOIN item i ON i.item_id = o.item_id
        JOIN item_type t ON t.type_id = o.type_id
        LEFT JOIN attribute a ON a.item_id = i.item_id AND a.key = 'Archived' AND a.value_int = 1
        GROUP BY i.scope_id, o.type_id
    ) d
    WHERE c.scope_id = d.scope_id AND c.type_id = d.type_id;
    RETURN NULL;
END $$;

-- Skips a scope being deleted: its count rows are cascading away.
CREATE FUNCTION item_type_count_item_delete() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    UPDATE item_type_count SET
        total_count = total_count - 1,
        archived_count = archived_count - (EXISTS (
            SELECT 1 FROM attribute a
            WHERE a.item_id = OLD.item_id AND a.key = 'Archived' AND a.value_int = 1))::int
    WHERE scope_id = OLD.scope_id
      AND type_id IN (SELECT type_id FROM item_item_type_link WHERE item_id = OLD.item_id)
      AND EXISTS (SELECT 1 FROM scope WHERE scope_id = OLD.scope_id);
    RETURN OLD;
END $$;

CREATE FUNCTION item_type_count_shift_archived(target_item bigint, delta integer) RETURNS void
LANGUAGE sql AS $$
    UPDATE item_type_count SET archived_count = archived_count + delta
    WHERE scope_id = (SELECT scope_id FROM item WHERE item_id = target_item)
      AND type_id IN (SELECT type_id FROM item_item_type_link WHERE item_id = target_item);
$$;

CREATE FUNCTION item_type_count_archive_insert() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM item_type_count_shift_archived(NEW.item_id, 1);
    RETURN NULL;
END $$;

CREATE FUNCTION item_type_count_archive_update() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM item_type_count_shift_archived(
        NEW.item_id,
        (NEW.key = 'Archived' AND COALESCE(NEW.value_int, 0) = 1)::int
        - (OLD.key = 'Archived' AND COALESCE(OLD.value_int, 0) = 1)::int);
    RETURN NULL;
END $$;

CREATE FUNCTION item_type_count_archive_delete() RETURNS trigger LANGUAGE plpgsql AS $$
BEGIN
    PERFORM item_type_count_shift_archived(OLD.item_id, -1);
    RETURN NULL;
END $$;

CREATE TRIGGER trg_type_count_link_insert AFTER INSERT ON item_item_type_link
    REFERENCING NEW TABLE AS new_links
    FOR EACH STATEMENT EXECUTE FUNCTION item_type_count_link_insert();
CREATE TRIGGER trg_type_count_link_delete AFTER DELETE ON item_item_type_link
    REFERENCING OLD TABLE AS old_links
    FOR EACH STATEMENT EXECUTE FUNCTION item_type_count_link_delete();
CREATE TRIGGER trg_type_count_item_delete BEFORE DELETE ON item
    FOR EACH ROW EXECUTE FUNCTION item_type_count_item_delete();
CREATE TRIGGER trg_type_count_archive_insert AFTER INSERT ON attribute
    FOR EACH ROW WHEN (NEW.key = 'Archived' AND NEW.value_int = 1)
    EXECUTE FUNCTION item_type_count_archive_insert();
CREATE TRIGGER trg_type_count_archive_update AFTER UPDATE ON attribute
    FOR EACH ROW WHEN ((OLD.key = 'Archived' AND COALESCE(OLD.value_int, 0) = 1)
        IS DISTINCT FROM (NEW.key = 'Archived' AND COALESCE(NEW.value_int, 0) = 1))
    EXECUTE FUNCTION item_type_count_archive_update();
CREATE TRIGGER trg_type_count_archive_delete AFTER DELETE ON attribute
    FOR EACH ROW WHEN (OLD.key = 'Archived' AND OLD.value_int = 1)
    EXECUTE FUNCTION item_type_count_archive_delete();
