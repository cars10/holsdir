-- The separate extraction folder holsdir claimed for the package. Recorded so it stays found
-- when the package folder gets another name on finishing.
ALTER TABLE packages ADD COLUMN extract_path TEXT;
