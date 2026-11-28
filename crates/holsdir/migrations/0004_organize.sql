-- Organizing (renaming and moving finished downloads into the media library).
-- organize: per-package override of the global setting; NULL = follow the setting.
ALTER TABLE packages ADD COLUMN organize INTEGER;
-- NULL (not organized) | pending | running | done | partial | failed
ALTER TABLE packages ADD COLUMN organize_status TEXT;
ALTER TABLE packages ADD COLUMN organize_note TEXT;
