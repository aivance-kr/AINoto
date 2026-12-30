-- SQLite: last_seen_at 컬럼은 page_visits 생성 때 만들었고 여기서는 인덱스만 더한다.
CREATE INDEX IF NOT EXISTS idx_page_visits_last_seen ON page_visits (visit_date, ip_hash, last_seen_at);
