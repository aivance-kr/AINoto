-- 뉴스레터 (이슈 #146). 시각은 UTC 저장.
-- status: pending(확인 대기) | confirmed | unsubscribed
CREATE TABLE IF NOT EXISTS newsletter_subscribers (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    email VARCHAR(255) NOT NULL,
    status VARCHAR(12) NOT NULL DEFAULT 'pending',
    confirm_token VARCHAR(64) NULL,
    unsub_token VARCHAR(64) NOT NULL,
    confirmed_at TIMESTAMP NULL DEFAULT NULL,
    unsubscribed_at TIMESTAMP NULL DEFAULT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
    UNIQUE KEY uq_newsletter_email (email),
    UNIQUE KEY uq_newsletter_unsub (unsub_token),
    KEY idx_newsletter_status (status)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;

-- 발송 큐에 올린 글(중복 발송 방지). 기능 도입 전 글은 보내지 않도록 기존 글을 미리 채운다.
CREATE TABLE IF NOT EXISTS newsletter_posts (
    post_id BIGINT NOT NULL PRIMARY KEY,
    queued_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
INSERT IGNORE INTO newsletter_posts (post_id) SELECT id FROM posts;
