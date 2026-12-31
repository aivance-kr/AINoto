-- post.created 를 이미 처리한 글 (이슈 #126). 먼저 넣은 쪽만 보내므로 등록과 예약 발행 스캔이 겹쳐도 글마다 한 번만 나간다.
-- 이미 공개된 글은 처리한 것으로 채우고, 아직 공개 전인 예약 글만 남긴다.
CREATE TABLE IF NOT EXISTS webhook_created_posts (
    post_id BIGINT NOT NULL PRIMARY KEY,
    claimed_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
INSERT IGNORE INTO webhook_created_posts (post_id) SELECT id FROM posts WHERE (published_at IS NULL OR published_at <= CURRENT_TIMESTAMP);
