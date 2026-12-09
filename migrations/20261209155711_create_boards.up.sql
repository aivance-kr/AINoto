-- Migration UP: boards
CREATE TABLE IF NOT EXISTS boards (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    slug VARCHAR(40) NOT NULL,
    name VARCHAR(80) NOT NULL,
    description VARCHAR(255) NULL,
    skin ENUM('list','blog') NOT NULL DEFAULT 'list',
    per_page SMALLINT NOT NULL DEFAULT 20,
    perm_list ENUM('all','member','admin') NOT NULL DEFAULT 'all',
    perm_read ENUM('all','member','admin') NOT NULL DEFAULT 'all',
    perm_write ENUM('all','member','admin') NOT NULL DEFAULT 'member',
    perm_comment ENUM('all','member','admin') NOT NULL DEFAULT 'member',
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP ON UPDATE CURRENT_TIMESTAMP,
    UNIQUE KEY uq_boards_slug (slug)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
