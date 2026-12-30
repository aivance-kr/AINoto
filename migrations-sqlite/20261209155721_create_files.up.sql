-- Migration UP: files (post 삭제 시 디스크 파일 정리는 컨트롤러/잡이 담당하므로 FK 캐스케이드를 두지 않는다)
CREATE TABLE IF NOT EXISTS files (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    post_id BIGINT NULL,
    user_id BIGINT NOT NULL,
    kind VARCHAR(10) NOT NULL CHECK (kind IN ('image','attachment')),
    original_name VARCHAR(255) NOT NULL,
    path VARCHAR(255) NOT NULL,
    mime VARCHAR(100) NULL,
    size BIGINT NOT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX idx_files_post ON files (post_id);
