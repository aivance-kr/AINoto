-- Migration UP: admin_totp (운영자 2단계 인증 시크릿. user_id 1행 = 운영자 1명, 시크릿은 AES-256-GCM 암호문)
CREATE TABLE IF NOT EXISTS admin_totp (
    user_id BIGINT PRIMARY KEY,
    secret_encrypted TEXT NOT NULL,
    nonce CHAR(24) NOT NULL,
    enabled_at TIMESTAMP NULL DEFAULT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
    CONSTRAINT fk_admin_totp_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
