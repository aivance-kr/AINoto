-- 게시판 검색 전문 인덱스 (이슈 #279). 제목·본문을 한 FULLTEXT(ngram) 인덱스로 묶어 LIKE '%..%' 전체 스캔을 피한다.
-- 검색은 이 인덱스로 후보만 좁히고 LIKE 로 다시 확인하므로 결과는 LIKE 와 같다(board_search::search).
-- - 불용어를 끄고 만든다: ngram 은 불용어("a" 등)가 든 토큰을 버려 "data" 같은 영어 단어가 검색되지 않는다.
-- - MariaDB 에는 ngram 파서가 없어 건너뛴다(검색은 인덱스 없이 LIKE 로 동작).
-- - 첫 FULLTEXT 인덱스는 테이블을 다시 만들고 그동안 글쓰기가 막힌다(런북: deployment-ainoto.md).
SET SESSION innodb_ft_enable_stopword = OFF;
-- - 이미 있으면 건너뛴다: 긴 ALTER 가 중간에 끊겨 기록만 실패로 남았을 때 다시 돌릴 수 있게.
SET @ft_sql = IF(VERSION() LIKE '%MariaDB%' OR EXISTS (SELECT 1 FROM information_schema.statistics
        WHERE table_schema = DATABASE() AND table_name = 'posts' AND index_name = 'ft_posts_search'),
    'DO 0',
    'ALTER TABLE posts ADD FULLTEXT KEY ft_posts_search (title, content) WITH PARSER ngram');
PREPARE ft_stmt FROM @ft_sql;
EXECUTE ft_stmt;
DEALLOCATE PREPARE ft_stmt;
SET SESSION innodb_ft_enable_stopword = ON;
