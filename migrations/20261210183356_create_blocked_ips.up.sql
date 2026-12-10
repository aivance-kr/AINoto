-- IP 차단 (이슈 #125). reason: manual(수동·무기한) | scanner | not_found(자동·기한부). 만료된 행은 필터가 무시한다
CREATE TABLE IF NOT EXISTS blocked_ips (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    ip VARCHAR(45) NOT NULL,
    reason VARCHAR(20) NOT NULL,
    blocked_until TIMESTAMP NULL DEFAULT NULL,
    note VARCHAR(255) NULL DEFAULT NULL,
    created_by_admin_id BIGINT NULL DEFAULT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE KEY uq_blocked_ips_ip (ip),
    KEY idx_blocked_ips_until (blocked_until)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
