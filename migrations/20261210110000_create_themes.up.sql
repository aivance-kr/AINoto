-- Migration UP: themes (런타임 테마. builtin=앱에 내장, 그 외는 업로드한 ZIP. active 는 정확히 1행)
CREATE TABLE IF NOT EXISTS themes (
    id BIGINT UNSIGNED AUTO_INCREMENT PRIMARY KEY,
    slug VARCHAR(40) NOT NULL,
    name VARCHAR(80) NOT NULL,
    version VARCHAR(20) NOT NULL DEFAULT '1.0.0',
    builtin TINYINT(1) NOT NULL DEFAULT 0,
    active TINYINT(1) NOT NULL DEFAULT 0,
    hash CHAR(64) NOT NULL DEFAULT '',
    size INT NOT NULL DEFAULT 0,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
    UNIQUE KEY uq_themes_slug (slug)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

INSERT INTO themes (slug, name, version, builtin, active) VALUES
    ('default', '기본', '1.0.0', 1, 1),
    ('dark', '다크', '1.0.0', 1, 0),
    ('violet', '바이올렛', '1.0.0', 1, 0),
    ('spring', '봄', '1.0.0', 1, 0);
