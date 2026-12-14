-- Migration DOWN: page_visits.last_seen_at
DROP INDEX idx_page_visits_last_seen ON page_visits;
ALTER TABLE page_visits DROP COLUMN last_seen_at;
