-- pg_trgm 확장은 다른 곳에서 쓸 수 있어 남긴다.
DROP INDEX IF EXISTS idx_posts_content_trgm;
DROP INDEX IF EXISTS idx_posts_title_trgm;
