-- 시리즈(연재) (이슈 #138). 글–시리즈는 다대다, 순서는 시리즈별 position
CREATE TABLE IF NOT EXISTS series (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    user_id BIGINT NOT NULL,
    title VARCHAR(200) NOT NULL,
    description VARCHAR(255) NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT fk_series_user FOREIGN KEY (user_id) REFERENCES users (id) ON DELETE CASCADE
);
CREATE INDEX idx_series_user ON series (user_id);
CREATE TABLE IF NOT EXISTS series_posts (
    series_id BIGINT NOT NULL,
    post_id BIGINT NOT NULL,
    position INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (series_id, post_id),
    CONSTRAINT fk_series_posts_series FOREIGN KEY (series_id) REFERENCES series (id) ON DELETE CASCADE,
    CONSTRAINT fk_series_posts_post FOREIGN KEY (post_id) REFERENCES posts (id) ON DELETE CASCADE
);
CREATE INDEX idx_series_posts_series ON series_posts (series_id, position);
CREATE INDEX idx_series_posts_post ON series_posts (post_id);
