-- 게시판 검색 trigram 인덱스 (이슈 #279). ILIKE '%..%' 가 그대로 이 인덱스를 쓴다(3글자 이상 단어가 있을 때).
-- pg_trgm 은 PostgreSQL 13+ 에서 신뢰(trusted) 확장이라 DB 에 CREATE 권한이 있는 소유자도 만들 수 있다.
-- DB 의 LC_CTYPE 가 C 면 한글이 trigram 에서 빠진다(런북: deployment-ainoto.md).
CREATE EXTENSION IF NOT EXISTS pg_trgm;
CREATE INDEX idx_posts_title_trgm ON posts USING gin (title gin_trgm_ops);
CREATE INDEX idx_posts_content_trgm ON posts USING gin (content gin_trgm_ops);
