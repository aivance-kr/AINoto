-- 휴지통(소프트 삭제, 이슈 #121). NULL 이면 활성 댓글
ALTER TABLE comments ADD COLUMN deleted_at TIMESTAMPTZ NULL DEFAULT NULL;
CREATE INDEX idx_comments_deleted ON comments (post_id, deleted_at, id);
