-- What a hoster plugin keeps for an account between restarts (e.g. an API token), encrypted
-- like the secret. Cleared when the credentials change.
ALTER TABLE accounts ADD COLUMN plugin_state_enc BLOB;
