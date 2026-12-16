-- Migration UP: 내장 테마 3종 추가 (백지 plain / 새벽 노트 dawn / 통신망 bbs, #251)
INSERT INTO themes (slug, name, version, builtin, active) VALUES
    ('plain', '백지', '1.0.0', 1, 0),
    ('dawn', '새벽 노트', '1.0.0', 1, 0),
    ('bbs', '통신망', '1.0.0', 1, 0);
