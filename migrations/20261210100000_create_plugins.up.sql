-- Migration UP: plugins (홈 슬롯에 붙는 플러그인. kind=builtin 은 내장 렌더러, wasm 은 업로드한 .wasm)
CREATE TABLE IF NOT EXISTS plugins (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    slug VARCHAR(40) NOT NULL,
    name VARCHAR(80) NOT NULL,
    description VARCHAR(255) NULL,
    version VARCHAR(20) NOT NULL DEFAULT '1.0.0',
    kind ENUM('builtin','wasm') NOT NULL DEFAULT 'builtin',
    builtin_key VARCHAR(40) NULL,
    wasm_path VARCHAR(255) NULL,
    wasm_hash CHAR(64) NULL,
    wasm_size INT NOT NULL DEFAULT 0,
    slot ENUM('home_top','home_main','home_bottom') NOT NULL DEFAULT 'home_main',
    enabled TINYINT(1) NOT NULL DEFAULT 0,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
    UNIQUE KEY uq_plugins_slug (slug),
    KEY idx_plugins_slot (slot, enabled)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

-- 샘플: 메인의 최신글 목록 (기본 사용 안 함이 아니라 켜 둔다)
INSERT INTO plugins (slug, name, description, kind, builtin_key, slot, enabled)
VALUES ('latest-posts', '최신글', '읽을 수 있는 게시판의 최신 글 10개', 'builtin', 'latest_posts', 'home_main', 1);
