-- 뉴스레터 (이슈 #146). 시각은 UTC 저장.
-- status: pending(확인 대기) | confirmed | unsubscribed
CREATE TABLE IF NOT EXISTS newsletter_subscribers (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    email VARCHAR(255) NOT NULL,
    status VARCHAR(12) NOT NULL DEFAULT 'pending',
    confirm_token VARCHAR(64) NULL,
    unsub_token VARCHAR(64) NOT NULL,
    confirmed_at TIMESTAMP NULL DEFAULT NULL,
    unsubscribed_at TIMESTAMP NULL DEFAULT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT uq_newsletter_email UNIQUE (email),
    CONSTRAINT uq_newsletter_unsub UNIQUE (unsub_token)
);
CREATE INDEX IF NOT EXISTS idx_newsletter_status ON newsletter_subscribers (status);

CREATE TABLE IF NOT EXISTS newsletter_posts (
    post_id BIGINT NOT NULL PRIMARY KEY,
    queued_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);
INSERT INTO newsletter_posts (post_id) SELECT id FROM posts WHERE TRUE ON CONFLICT DO NOTHING;
