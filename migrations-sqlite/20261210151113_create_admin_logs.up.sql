-- Migration UP: admin_logs (관리자 활동 로그. 운영자가 탈퇴해도 남아야 해서 FK 대신 이메일 스냅샷을 둔다)
CREATE TABLE IF NOT EXISTS admin_logs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    admin_id BIGINT NOT NULL,
    admin_email VARCHAR(190) NOT NULL,
    method VARCHAR(10) NOT NULL,
    path VARCHAR(500) NOT NULL,
    ip_hash VARCHAR(64) NOT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX idx_admin_logs_created ON admin_logs (created_at DESC);
CREATE INDEX idx_admin_logs_admin ON admin_logs (admin_id, created_at DESC);
