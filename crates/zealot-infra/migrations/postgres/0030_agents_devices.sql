-- Z-E17-004 (Sync v2, Design §2 and §6): agent and rules users, one key per
-- user per device.
--
-- A key is one user on one device (Spec R20a): api_key's label becomes the
-- device name, unique per user, and gains the time it was last used (the
-- Devices list's "last sync" until sync exists). Existing keys that share a
-- name get their ID appended, so every key stays valid and can be told apart.
--
-- Every scope gets a rules user (kind rules, editor). Rules write as it, and
-- their revisions also carry the rule's ID.

ALTER TABLE api_key RENAME COLUMN label TO device;
ALTER TABLE api_key ADD COLUMN last_used_at timestamp;

UPDATE api_key SET device = device || ' #' || api_key_id
WHERE EXISTS (SELECT 1 FROM api_key older
              WHERE older.account_id = api_key.account_id
                AND older.device = api_key.device
                AND older.api_key_id < api_key.api_key_id);

ALTER TABLE api_key ADD CONSTRAINT u_api_key_account_device UNIQUE (account_id, device);

-- Agents and rules users have no password: '!' is never a valid hash, and
-- password sign-in only looks at people. A scope made later gets its rules
-- user the first time one of its rules runs.
-- Existing scopes get theirs.
DO $$
DECLARE
    s record;
    rules_user bigint;
BEGIN
    FOR s IN SELECT scope_id, name FROM scope ORDER BY scope_id LOOP
        INSERT INTO account (username, email, password, given_name, surname, kind)
        VALUES ('Rules (' || substr(s.name, 1, 21) || ')',
                'rules-' || s.scope_id || '@rules.invalid', '!', 'Rules', '', 'rules')
        RETURNING account_id INTO rules_user;
        INSERT INTO scope_member (scope_id, account_id, role) VALUES (s.scope_id, rules_user, 'editor');
    END LOOP;
END $$;
