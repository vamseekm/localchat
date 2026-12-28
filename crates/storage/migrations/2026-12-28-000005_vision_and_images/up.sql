ALTER TABLE local_weights ADD COLUMN mmproj_path TEXT;
ALTER TABLE local_weights ADD COLUMN mmproj_size_bytes BIGINT;
ALTER TABLE attachments ADD COLUMN content_blob BLOB;
ALTER TABLE attachments ADD COLUMN image_width INTEGER;
ALTER TABLE attachments ADD COLUMN image_height INTEGER;
