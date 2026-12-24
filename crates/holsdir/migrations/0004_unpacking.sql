-- The files a running extraction creates (JSON array of full paths). Still set after a crash, so
-- the next run can delete the half-written ones first.
ALTER TABLE archive_sets ADD COLUMN unpacking TEXT;
