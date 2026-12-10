-- 휴지통(소프트 삭제, 이슈 #121). NULL 이면 활성 댓글
ALTER TABLE comments
    ADD COLUMN deleted_at TIMESTAMP NULL DEFAULT NULL AFTER content,
    ADD KEY idx_comments_deleted (post_id, deleted_at, id);
