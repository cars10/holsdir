-- The default went from 1000 to 500. Saving any setting stores all of them, so most installs hold
-- the old default without anyone having picked it.
DELETE FROM settings WHERE key = 'progress_interval_ms' AND value_json = '1000';
