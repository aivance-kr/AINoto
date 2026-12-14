-- 이탈 페이지 집계 (이슈 #216). (IP 해시 × 날짜) 단위로 그날 마지막으로 본 페이지를 구하기 위해 마지막 방문 시각을 둔다.
ALTER TABLE page_visits ADD COLUMN last_seen_at TIMESTAMP NULL;
UPDATE page_visits SET last_seen_at = created_at;
ALTER TABLE page_visits MODIFY last_seen_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP;
CREATE INDEX idx_page_visits_last_seen ON page_visits (visit_date, ip_hash, last_seen_at);
