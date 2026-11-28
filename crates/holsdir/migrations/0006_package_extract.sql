-- Per-package override of the global extract setting; NULL = follow the setting.
ALTER TABLE packages ADD COLUMN extract INTEGER;
