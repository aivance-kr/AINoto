-- 리다이렉트 관리 (이슈 #139). from_path/to_path 는 쿼리스트링 없는 내부 경로만 저장한다
CREATE TABLE IF NOT EXISTS redirects (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    from_path VARCHAR(255) NOT NULL,
    to_path VARCHAR(255) NOT NULL,
    status_code SMALLINT NOT NULL DEFAULT 301,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
    UNIQUE KEY uq_redirects_from (from_path),
    CONSTRAINT chk_redirects_status CHECK (status_code IN (301, 302))
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
