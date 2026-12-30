-- Migration UP: themes (런타임 테마. builtin=앱에 내장, 그 외는 업로드한 ZIP. active 는 정확히 1행)
CREATE TABLE IF NOT EXISTS themes (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    slug VARCHAR(40) COLLATE NOCASE NOT NULL,
    name VARCHAR(80) NOT NULL,
    version VARCHAR(20) NOT NULL DEFAULT '1.0.0',
    builtin BOOLEAN NOT NULL DEFAULT FALSE,
    active BOOLEAN NOT NULL DEFAULT FALSE,
    hash VARCHAR(64) NOT NULL DEFAULT '',
    size INTEGER NOT NULL DEFAULT 0,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE UNIQUE INDEX uq_themes_slug ON themes (slug);
CREATE TRIGGER trg_themes_updated_at AFTER UPDATE ON themes FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE themes SET updated_at = CURRENT_TIMESTAMP WHERE rowid = NEW.rowid;
END;

INSERT INTO themes (slug, name, version, builtin, active) VALUES
    ('default', '기본', '1.0.0', TRUE, TRUE),
    ('dark', '다크', '1.0.0', TRUE, FALSE),
    ('violet', '바이올렛', '1.0.0', TRUE, FALSE),
    ('spring', '봄', '1.0.0', TRUE, FALSE);
