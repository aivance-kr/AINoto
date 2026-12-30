-- 소셜 로그인 연동 (이슈 #145). 액세스·리프레시 토큰은 저장하지 않는다
CREATE TABLE IF NOT EXISTS social_accounts (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id BIGINT NOT NULL,
    provider VARCHAR(10) NOT NULL CHECK (provider IN ('google','naver','kakao')),
    provider_user_id VARCHAR(255) NOT NULL,
    provider_email VARCHAR(190) NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT uq_social_provider_user UNIQUE (provider, provider_user_id),
    CONSTRAINT uq_social_user_provider UNIQUE (user_id, provider),
    CONSTRAINT fk_social_accounts_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE
);
