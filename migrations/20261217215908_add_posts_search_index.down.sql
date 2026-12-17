SET @ft_sql = IF(EXISTS (SELECT 1 FROM information_schema.statistics
        WHERE table_schema = DATABASE() AND table_name = 'posts' AND index_name = 'ft_posts_search'),
    'ALTER TABLE posts DROP KEY ft_posts_search', 'DO 0');
PREPARE ft_stmt FROM @ft_sql;
EXECUTE ft_stmt;
DEALLOCATE PREPARE ft_stmt;
