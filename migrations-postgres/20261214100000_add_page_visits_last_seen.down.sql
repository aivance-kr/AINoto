-- Migration DOWN: page_visits.last_seen_at
DROP INDEX IF EXISTS idx_page_visits_last_seen;
ALTER TABLE page_visits DROP COLUMN IF EXISTS last_seen_at;
