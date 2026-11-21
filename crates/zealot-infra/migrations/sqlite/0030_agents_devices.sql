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
ALTER TABLE api_key ADD COLUMN last_used_at TEXT;

UPDATE api_key SET device = device || ' #' || api_key_id
WHERE EXISTS (SELECT 1 FROM api_key older
              WHERE older.account_id = api_key.account_id
                AND older.device = api_key.device
                AND older.api_key_id < api_key.api_key_id);

CREATE UNIQUE INDEX u_api_key_account_device ON api_key (account_id, device);

-- Agents and rules users have no password: '!' is never a valid hash, and
-- password sign-in only looks at people. A scope made later gets its rules
-- user the first time one of its rules runs.
-- Existing scopes get theirs. The email carries the scope ID, which joins
-- each new rules user to its scope.
INSERT INTO account (username, email, password, given_name, surname, kind)
    SELECT 'Rules (' || substr(name, 1, 21) || ')',
           'rules-' || scope_id || '@rules.invalid', '!', 'Rules', '', 'rules'
    FROM scope ORDER BY scope_id;
INSERT INTO scope_member (scope_id, account_id, role)
    SELECT CAST(substr(a.email, 7, instr(a.email, '@') - 7) AS INTEGER), a.account_id, 'editor'
    FROM account a
    WHERE a.kind = 'rules'
      AND NOT EXISTS (SELECT 1 FROM scope_member m WHERE m.account_id = a.account_id);
