-- 실시간 채팅 (이슈 #39, 상위 #38): 방, 메시지, 채팅 금지
CREATE TABLE chat_rooms (
    id          BIGINT AUTO_INCREMENT PRIMARY KEY,
    slug        VARCHAR(40)  NOT NULL,
    name        VARCHAR(80)  NOT NULL,
    description VARCHAR(255) NULL,
    perm        ENUM('member','admin') NOT NULL DEFAULT 'member',
    sort_order  INT          NOT NULL DEFAULT 0,
    is_active   TINYINT(1)   NOT NULL DEFAULT 1,
    created_at  TIMESTAMP    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at  TIMESTAMP    NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
    UNIQUE KEY uq_chat_rooms_slug (slug)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

-- user_id 는 FK 를 걸지 않는다(탈퇴·정리된 회원의 메시지도 남는다). 삭제는 content 를 비우고 deleted_at 을 채운다
CREATE TABLE chat_messages (
    id            BIGINT AUTO_INCREMENT PRIMARY KEY,
    room_id       BIGINT       NOT NULL,
    user_id       BIGINT       NOT NULL,
    content       VARCHAR(500) NOT NULL,
    client_msg_id CHAR(36)     NOT NULL,
    deleted_at    TIMESTAMP    NULL,
    created_at    TIMESTAMP    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE KEY uq_chat_messages_client (user_id, client_msg_id),
    KEY idx_chat_messages_room (room_id, id),
    CONSTRAINT fk_chat_messages_room FOREIGN KEY (room_id) REFERENCES chat_rooms (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

-- expires_at 이 NULL 이면 무기한 금지
CREATE TABLE chat_bans (
    id         BIGINT AUTO_INCREMENT PRIMARY KEY,
    user_id    BIGINT       NOT NULL,
    reason     VARCHAR(255) NOT NULL DEFAULT '',
    expires_at TIMESTAMP    NULL,
    created_by BIGINT       NOT NULL,
    created_at TIMESTAMP    NOT NULL DEFAULT CURRENT_TIMESTAMP,
    KEY idx_chat_bans_user (user_id, expires_at)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
