ALTER TABLE comments
    DROP KEY idx_comments_deleted,
    DROP COLUMN deleted_at;
