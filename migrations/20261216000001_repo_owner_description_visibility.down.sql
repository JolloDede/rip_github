DROP INDEX IF EXISTS repo_owner_id;
DROP INDEX IF EXISTS repo_path_unique;
DROP INDEX IF EXISTS repo_owner_name_unique;

ALTER TABLE repo DROP COLUMN visibility;
ALTER TABLE repo DROP COLUMN description;
ALTER TABLE repo DROP COLUMN owner_id;
