-- 웹훅 (이슈 #142). events 는 쉼표로 구분한 이벤트 이름(JSON 컬럼은 DB 별 바인딩이 달라 TEXT 로 둔다).
-- secret 이 비면 서명 헤더를 보내지 않는다. 평문 저장이므로 화면·로그에 다시 내보내지 않는다.
CREATE TABLE IF NOT EXISTS webhooks (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    url VARCHAR(255) NOT NULL,
    events VARCHAR(255) NOT NULL,
    secret VARCHAR(64) NULL,
    is_active TINYINT(1) NOT NULL DEFAULT 1,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
    KEY idx_webhooks_active (is_active)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
