ALTER TABLE posts ADD COLUMN is_secret BOOLEAN NOT NULL DEFAULT FALSE;
CREATE INDEX idx_posts_secret ON posts (board_id, is_secret, id DESC);
