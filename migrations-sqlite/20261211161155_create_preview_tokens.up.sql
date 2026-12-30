-- 미리보기 공유 링크 (이슈 #135). 토큰 원문은 저장하지 않고 SHA-256 hex(64자)만 둔다. 만료 기반, 폐기는 행 삭제
CREATE TABLE IF NOT EXISTS preview_tokens (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    post_id BIGINT NOT NULL,
    token_hash CHAR(64) NOT NULL,
    expires_at TIMESTAMP NOT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT uq_preview_tokens_hash UNIQUE (token_hash),
    CONSTRAINT fk_preview_tokens_post FOREIGN KEY (post_id) REFERENCES posts (id) ON DELETE CASCADE
);
CREATE INDEX idx_preview_tokens_post ON preview_tokens (post_id);
