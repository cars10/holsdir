-- Never read: the password that opened an archive is already in the package and the
-- global password list, so this was only a needless plaintext copy.
ALTER TABLE archive_sets DROP COLUMN password_used;
