ALTER TABLE posts
    DROP KEY idx_posts_published,
    DROP COLUMN published_at;
