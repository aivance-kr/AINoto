-- Migration DOWN: create_post_likes
ALTER TABLE posts DROP COLUMN like_count;
DROP TABLE IF EXISTS post_likes;
