-- 글 수정 이력 (이슈 #133). 수정 직전 상태를 1행씩 남긴다. 글당 최대 50개(앱이 정리). tags 는 태그명을 쉼표로 합친 값
CREATE TABLE IF NOT EXISTS post_revisions (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    post_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    title VARCHAR(200) NOT NULL,
    content TEXT NOT NULL,
    summary VARCHAR(300) NOT NULL DEFAULT '',
    meta_description VARCHAR(300) NULL DEFAULT NULL,
    tags VARCHAR(400) NOT NULL DEFAULT '',
    is_notice BOOLEAN NOT NULL DEFAULT FALSE,
    is_secret BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT fk_post_revisions_post FOREIGN KEY (post_id) REFERENCES posts (id) ON DELETE CASCADE
);
CREATE INDEX idx_post_revisions_post ON post_revisions (post_id, id);
