-- Migration UP: plugins (홈 슬롯에 붙는 플러그인. kind=builtin 은 내장 렌더러, wasm 은 업로드한 .wasm)
CREATE TABLE IF NOT EXISTS plugins (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    slug VARCHAR(40) COLLATE NOCASE NOT NULL,
    name VARCHAR(80) NOT NULL,
    description VARCHAR(255) NULL,
    version VARCHAR(20) NOT NULL DEFAULT '1.0.0',
    kind VARCHAR(10) NOT NULL DEFAULT 'builtin' CHECK (kind IN ('builtin','wasm')),
    builtin_key VARCHAR(40) NULL,
    wasm_path VARCHAR(255) NULL,
    wasm_hash VARCHAR(64) NULL,
    wasm_size INTEGER NOT NULL DEFAULT 0,
    slot VARCHAR(12) NOT NULL DEFAULT 'home_main' CHECK (slot IN ('home_top','home_main','home_bottom')),
    enabled BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE UNIQUE INDEX uq_plugins_slug ON plugins (slug);
CREATE INDEX idx_plugins_slot ON plugins (slot, enabled);
CREATE TRIGGER trg_plugins_updated_at AFTER UPDATE ON plugins FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE plugins SET updated_at = CURRENT_TIMESTAMP WHERE rowid = NEW.rowid;
END;

-- 샘플: 메인의 최신글 목록 (기본 사용 안 함이 아니라 켜 둔다)
INSERT INTO plugins (slug, name, description, kind, builtin_key, slot, enabled)
VALUES ('latest-posts', '최신글', '읽을 수 있는 게시판의 최신 글 10개', 'builtin', 'latest_posts', 'home_main', TRUE);
