-- 댓글 승인 상태 (이슈 #122). 기존 댓글은 기본값 approved 로 노출이 유지된다
ALTER TABLE comments
    ADD COLUMN status ENUM('approved','pending') NOT NULL DEFAULT 'approved' AFTER content,
    ADD KEY idx_comments_status (post_id, status, id);
