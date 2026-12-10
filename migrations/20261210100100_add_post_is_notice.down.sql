-- Migration DOWN: add_post_is_notice
ALTER TABLE posts
    DROP KEY idx_posts_notice,
    DROP COLUMN is_notice;
