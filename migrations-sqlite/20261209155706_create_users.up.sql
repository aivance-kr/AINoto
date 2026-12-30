-- Migration UP: users (SQLite)
-- updated_at 은 표마다 트리거로 갱신한다(MySQL ON UPDATE CURRENT_TIMESTAMP 대체).

CREATE TABLE IF NOT EXISTS users (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    email VARCHAR(190) COLLATE NOCASE NOT NULL,
    password_hash VARCHAR(255) NOT NULL,
    nickname VARCHAR(40) NOT NULL,
    role VARCHAR(10) NOT NULL DEFAULT 'member' CHECK (role IN ('member','admin')),
    status VARCHAR(10) NOT NULL DEFAULT 'pending' CHECK (status IN ('pending','active','withdrawn')),
    email_verified_at TIMESTAMP NULL DEFAULT NULL,
    withdrawn_at TIMESTAMP NULL DEFAULT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE UNIQUE INDEX uq_users_email ON users (email);
CREATE TRIGGER trg_users_updated_at AFTER UPDATE ON users FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE users SET updated_at = CURRENT_TIMESTAMP WHERE rowid = NEW.rowid;
END;
