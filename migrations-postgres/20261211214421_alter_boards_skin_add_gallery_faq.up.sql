-- 게시판 스킨에 갤러리형(gallery)·FAQ형(faq) 추가 (#148)
ALTER TABLE boards DROP CONSTRAINT boards_skin_check;
ALTER TABLE boards ADD CONSTRAINT boards_skin_check CHECK (skin IN ('list','blog','gallery','faq'));
