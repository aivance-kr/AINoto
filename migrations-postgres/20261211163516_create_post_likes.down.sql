-- Migration DOWN: create_post_likes
ALTER TABLE posts DROP COLUMN IF EXISTS like_count;
DROP TABLE IF EXISTS post_likes;
