-- Migration DOWN: add_post_is_notice
DROP INDEX IF EXISTS idx_posts_notice;
ALTER TABLE posts DROP COLUMN IF EXISTS is_notice;
