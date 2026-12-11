-- 방문 통계 (이슈 #140). 원문 IP·UA·쿼리스트링은 저장하지 않는다(ip_hash 만).
-- (path, ip_hash, visit_date) 유니크라 같은 IP 가 같은 페이지를 하루에 여러 번 봐도 1행(일별 순방문자 기준)
CREATE TABLE IF NOT EXISTS page_visits (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    path VARCHAR(255) NOT NULL,
    referrer VARCHAR(255) NULL,
    ip_hash CHAR(64) NOT NULL,
    visit_date DATE NOT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE KEY uq_page_visits_day (path, ip_hash, visit_date),
    KEY idx_page_visits_date (visit_date, path)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
