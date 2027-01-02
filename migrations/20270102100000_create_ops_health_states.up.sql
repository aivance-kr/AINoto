-- 운영 점검 항목의 직전 상태 (이슈 #137). 정상에서 주의로 바꾼 쪽만 메일을 보내므로 재시작하거나 인스턴스가 여럿이어도 한 번만 나간다.
CREATE TABLE IF NOT EXISTS ops_health_states (
    name VARCHAR(50) NOT NULL PRIMARY KEY,
    level VARCHAR(10) NOT NULL
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
