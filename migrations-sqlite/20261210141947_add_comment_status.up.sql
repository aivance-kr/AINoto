-- 댓글 승인 상태 (이슈 #122). 기존 댓글은 기본값 approved 로 노출이 유지된다
ALTER TABLE comments ADD COLUMN status VARCHAR(10) NOT NULL DEFAULT 'approved' CHECK (status IN ('approved','pending'));
CREATE INDEX idx_comments_status ON comments (post_id, status, id);
