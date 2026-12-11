-- 주의: gallery/faq 스킨을 쓰는 게시판이 남아 있으면 실패한다.
-- 실행 전 `UPDATE boards SET skin = 'list' WHERE skin IN ('gallery','faq');` 로 되돌릴 것.
ALTER TABLE boards DROP CONSTRAINT boards_skin_check;
ALTER TABLE boards ADD CONSTRAINT boards_skin_check CHECK (skin IN ('list','blog'));
