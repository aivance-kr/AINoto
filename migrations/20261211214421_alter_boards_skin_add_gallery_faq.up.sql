-- 게시판 스킨에 갤러리형(gallery)·FAQ형(faq) 추가 (#148)
ALTER TABLE boards MODIFY COLUMN skin ENUM('list','blog','gallery','faq') NOT NULL DEFAULT 'list';
