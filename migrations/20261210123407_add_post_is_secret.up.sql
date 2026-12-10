ALTER TABLE posts
    ADD COLUMN is_secret TINYINT(1) NOT NULL DEFAULT 0 AFTER is_notice,
    ADD KEY idx_posts_secret (board_id, is_secret, id DESC);
