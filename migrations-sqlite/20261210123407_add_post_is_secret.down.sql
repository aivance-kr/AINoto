DROP INDEX IF EXISTS idx_posts_secret;
ALTER TABLE posts DROP COLUMN is_secret;
