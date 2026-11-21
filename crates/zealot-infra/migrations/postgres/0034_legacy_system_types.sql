-- Z-E17-012: system types travel by name (Design §1), so a replica can only
-- resolve the system types its own migrations create. A database from the
-- old schema can hold others (production has "Tracker"), and a replica's
-- bootstrap refuses them ("unknown system type"). Such a type becomes a type
-- of the scope whose items use it most (else the first scope), owned by that
-- scope's owner. It keeps its ID, so items keep their types. A type left with
-- no scope or owner stays as it is.

WITH target AS (
    SELECT t.type_id,
           COALESCE(
               (SELECT i.scope_id
                FROM item_item_type_link l
                JOIN item i ON i.item_id = l.item_id
                WHERE l.type_id = t.type_id
                GROUP BY i.scope_id
                ORDER BY count(*) DESC, i.scope_id
                LIMIT 1),
               (SELECT min(scope_id) FROM scope)
           ) AS scope_id
    FROM item_type t
    WHERE t.account_id IS NULL
      AND t.name NOT IN ('Plan', 'Repeat', 'Template', 'Statistic', 'Saved View')
),
owned AS (
    SELECT target.type_id, target.scope_id,
           (SELECT m.account_id FROM scope_member m
            WHERE m.scope_id = target.scope_id AND m.role = 'owner'
            ORDER BY m.account_id LIMIT 1) AS account_id
    FROM target
)
UPDATE item_type t
SET scope_id = owned.scope_id,
    account_id = owned.account_id
FROM owned
WHERE t.type_id = owned.type_id
  AND owned.scope_id IS NOT NULL
  AND owned.account_id IS NOT NULL;
