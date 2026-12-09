-- Migration UP: post_views (IP+일자 단위 조회수 중복 방지, ip_hash 는 salt 적용 SHA-256)
CREATE TABLE IF NOT EXISTS post_views (
    post_id BIGINT NOT NULL,
    ip_hash CHAR(64) NOT NULL,
    view_date DATE NOT NULL,
    PRIMARY KEY (post_id, ip_hash, view_date),
    CONSTRAINT fk_post_views_post FOREIGN KEY (post_id) REFERENCES posts (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
