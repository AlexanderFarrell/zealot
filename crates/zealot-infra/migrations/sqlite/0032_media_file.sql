-- Z-E17-007 (Sync v2, Design §5): the media manifest.
--
-- Media bytes stay files under the media folder. media_file lists them per
-- scope (path, size, SHA-256) and syncs like any other row; a replica
-- fetches the bytes by manifest row and checks the hash. A rename is a path
-- change, a delete a `deleted` marker. IDs come from the shared counter.
-- The manifest starts empty: existing files are added by the next scan.

CREATE TABLE media_file (
    media_id   INTEGER PRIMARY KEY,
    scope_id   INTEGER NOT NULL REFERENCES scope(scope_id) ON DELETE CASCADE,
    path       TEXT    NOT NULL,
    size       INTEGER NOT NULL,
    hash       TEXT    NOT NULL,
    deleted    INTEGER,
    created_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now')),
    updated_at INTEGER NOT NULL DEFAULT (strftime('%s', 'now'))
);
CREATE INDEX idx_media_file_scope_path ON media_file (scope_id, path);

CREATE TRIGGER trg_media_file_id_required BEFORE INSERT ON media_file
WHEN NEW.media_id IS NULL OR NEW.media_id < 0
BEGIN
    SELECT RAISE(ABORT, 'ID lease used up: the hub must issue a new one')
    WHERE (SELECT role FROM id_counter) = 'replica';
    SELECT RAISE(ABORT, 'media_file.media_id must be taken from id_counter');
END;
CREATE TRIGGER trg_media_file_id_counter AFTER INSERT ON media_file
WHEN NEW.media_id >= (SELECT next_id FROM id_counter)
     AND ((SELECT end_id FROM id_counter) IS NULL OR NEW.media_id < (SELECT end_id FROM id_counter))
BEGIN
    UPDATE id_counter SET next_id = NEW.media_id + 1;
END;
