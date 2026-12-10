-- Migration UP: add_post_is_notice — 게시판 공지글(상단 고정, 게시판당 최대 5개는 앱에서 검증)
ALTER TABLE posts
    ADD COLUMN is_notice TINYINT(1) NOT NULL DEFAULT 0 AFTER comment_count,
    ADD KEY idx_posts_notice (board_id, is_notice, id DESC);
