ALTER TABLE posts
    DROP KEY idx_posts_secret,
    DROP COLUMN is_secret;
