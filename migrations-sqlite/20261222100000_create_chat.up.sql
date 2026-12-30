-- 실시간 채팅 (이슈 #39, 상위 #38): 방, 메시지, 채팅 금지
CREATE TABLE chat_rooms (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    slug        VARCHAR(40)  NOT NULL,
    name        VARCHAR(80)  NOT NULL,
    description VARCHAR(255) NULL,
    perm        VARCHAR(10)  NOT NULL DEFAULT 'member' CHECK (perm IN ('member','admin')),
    sort_order  INTEGER      NOT NULL DEFAULT 0,
    is_active   BOOLEAN      NOT NULL DEFAULT TRUE,
    created_at  TIMESTAMP  NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at  TIMESTAMP  NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE UNIQUE INDEX uq_chat_rooms_slug ON chat_rooms (slug);
CREATE TRIGGER trg_chat_rooms_updated_at AFTER UPDATE ON chat_rooms FOR EACH ROW WHEN NEW.updated_at = OLD.updated_at
BEGIN
    UPDATE chat_rooms SET updated_at = CURRENT_TIMESTAMP WHERE rowid = NEW.rowid;
END;

-- user_id 는 FK 를 걸지 않는다(탈퇴·정리된 회원의 메시지도 남는다). 삭제는 content 를 비우고 deleted_at 을 채운다
CREATE TABLE chat_messages (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    room_id       BIGINT       NOT NULL,
    user_id       BIGINT       NOT NULL,
    content       VARCHAR(500) NOT NULL,
    client_msg_id CHAR(36)     NOT NULL,
    deleted_at    TIMESTAMP  NULL,
    created_at    TIMESTAMP  NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT uq_chat_messages_client UNIQUE (user_id, client_msg_id),
    CONSTRAINT fk_chat_messages_room FOREIGN KEY (room_id) REFERENCES chat_rooms (id) ON DELETE CASCADE
);
CREATE INDEX idx_chat_messages_room ON chat_messages (room_id, id);

-- expires_at 이 NULL 이면 무기한 금지
CREATE TABLE chat_bans (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id    BIGINT       NOT NULL,
    reason     VARCHAR(255) NOT NULL DEFAULT '',
    expires_at TIMESTAMP  NULL,
    created_by BIGINT       NOT NULL,
    created_at TIMESTAMP  NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE INDEX idx_chat_bans_user ON chat_bans (user_id, expires_at);
