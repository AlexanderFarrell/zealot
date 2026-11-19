-- Z-E17-007 (Sync v2, Design §5): the media manifest. See the SQLite
-- migration for the model.

CREATE TABLE media_file (
    media_id   bigint PRIMARY KEY DEFAULT zealot_next_id(),
    scope_id   bigint NOT NULL REFERENCES scope(scope_id) ON DELETE CASCADE,
    path       text   NOT NULL,
    size       bigint NOT NULL,
    hash       text   NOT NULL,
    deleted    bigint,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX idx_media_file_scope_path ON media_file (scope_id, path);

CREATE TRIGGER trg_media_file_id_counter AFTER INSERT ON media_file
    FOR EACH ROW EXECUTE FUNCTION zealot_id_counter_bump('media_id');
