ALTER TABLE posts
    DROP KEY idx_posts_deleted,
    DROP COLUMN deleted_at;
