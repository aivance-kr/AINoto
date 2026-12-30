-- Migration UP: boards
CREATE TABLE IF NOT EXISTS boards (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    slug VARCHAR(40) COLLATE NOCASE NOT NULL,
    name VARCHAR(80) NOT NULL,
    description VARCHAR(255) NULL,
    skin VARCHAR(10) NOT NULL DEFAULT 'list' CHECK (skin IN ('list','blog','gallery','faq')),
    per_page SMALLINT NOT NULL DEFAULT 20,
    perm_list VARCHAR(10) NOT NULL DEFAULT 'all' CHECK (perm_list IN ('all','member','admin')),
    perm_read VARCHAR(10) NOT NULL DEFAULT 'all' CHECK (perm_read IN ('all','member','admin')),
    perm_write VARCHAR(10) NOT NULL DEFAULT 'member' CHECK (perm_write IN ('all','member','admin')),
    perm_comment VARCHAR(10) NOT NULL DEFAULT 'member' CHECK (perm_comment IN ('all','member','admin')),
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE UNIQUE INDEX uq_boards_slug ON boards (slug);
CREATE TRIGGER trg_boards_updated_at AFTER UPDATE ON boards FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE boards SET updated_at = CURRENT_TIMESTAMP WHERE rowid = NEW.rowid;
END;
