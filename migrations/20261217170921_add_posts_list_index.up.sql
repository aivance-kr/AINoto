-- 목록·건수 커버링 인덱스 (이슈 #274). 목록 필터(공지 제외·삭제 안 됨·예약 발행·작성자) 컬럼을 모두 담아
-- COUNT(*) 와 OFFSET 건너뛰기를 테이블 행 조회 없이 인덱스만으로 처리한다.
ALTER TABLE posts
    ADD KEY idx_posts_list (board_id, is_notice, deleted_at, id DESC, published_at, user_id);
