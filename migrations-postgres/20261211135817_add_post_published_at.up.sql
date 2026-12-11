-- 예약 발행 (이슈 #134). NULL 이면 예약 없음(즉시 발행). 미래 시각이면 그 시각까지 작성자·운영자만 본다.
ALTER TABLE posts ADD COLUMN published_at TIMESTAMPTZ NULL;
CREATE INDEX idx_posts_published ON posts (board_id, published_at, id DESC);
