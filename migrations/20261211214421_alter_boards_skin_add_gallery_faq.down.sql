-- 주의: gallery/faq 스킨을 쓰는 게시판이 남아 있으면 실패한다.
-- 실행 전 `UPDATE boards SET skin = 'list' WHERE skin IN ('gallery','faq');` 로 되돌릴 것.
ALTER TABLE boards MODIFY COLUMN skin ENUM('list','blog') NOT NULL DEFAULT 'list';
