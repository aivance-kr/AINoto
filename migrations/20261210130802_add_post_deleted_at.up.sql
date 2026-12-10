-- 휴지통(소프트 삭제, 이슈 #121). NULL 이면 활성 글
ALTER TABLE posts
    ADD COLUMN deleted_at TIMESTAMP NULL DEFAULT NULL AFTER updated_at,
    ADD KEY idx_posts_deleted (board_id, deleted_at, id DESC);
