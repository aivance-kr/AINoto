-- 목록·건수 커버링 인덱스 (이슈 #274). 목록 필터 컬럼을 모두 담아 COUNT(*)·OFFSET 을 인덱스만으로 처리한다.
CREATE INDEX idx_posts_list ON posts (board_id, is_notice, deleted_at, id DESC, published_at, user_id);
