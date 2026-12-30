-- Migration DOWN: page_visits 인덱스
DROP INDEX IF EXISTS idx_page_visits_last_seen;
