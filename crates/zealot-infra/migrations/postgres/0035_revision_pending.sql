-- Z-E17-013: the daemon checks for unpushed work every couple of seconds
-- (push window, `pending` in /sync/status). Only pending revisions are
-- indexed, so the check stays cheap as history grows.
CREATE INDEX IF NOT EXISTS idx_revision_pending ON revision (change_set_id, edited_at)
WHERE state = 'pending';
