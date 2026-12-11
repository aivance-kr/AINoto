-- 글 수정 이력 (이슈 #133). 수정 직전 상태를 1행씩 남긴다. 글당 최대 50개(앱이 정리). tags 는 태그명을 쉼표로 합친 값
CREATE TABLE IF NOT EXISTS post_revisions (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    post_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    title VARCHAR(200) NOT NULL,
    content MEDIUMTEXT NOT NULL,
    summary VARCHAR(300) NOT NULL DEFAULT '',
    meta_description VARCHAR(300) NULL DEFAULT NULL,
    tags VARCHAR(400) NOT NULL DEFAULT '',
    is_notice TINYINT(1) NOT NULL DEFAULT 0,
    is_secret TINYINT(1) NOT NULL DEFAULT 0,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    KEY idx_post_revisions_post (post_id, id),
    CONSTRAINT fk_post_revisions_post FOREIGN KEY (post_id) REFERENCES posts (id) ON DELETE CASCADE
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
