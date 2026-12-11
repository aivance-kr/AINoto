-- 백업 목록 (이슈 #150). 파일은 storage/backups/ 에 두고 이 표가 목록의 기준이다(경로는 filename 으로만 만든다).
-- status: pending(요청됨) → running(생성 중) → ready(다운로드 가능) / failed.
-- 백업 대상에서 이 표 자신은 제외한다(복원하면 없는 파일을 가리키는 행이 생기므로).
CREATE TABLE IF NOT EXISTS backups (
    id BIGINT AUTO_INCREMENT PRIMARY KEY,
    filename VARCHAR(100) NOT NULL,
    status VARCHAR(10) NOT NULL DEFAULT 'pending',
    size_bytes BIGINT NOT NULL DEFAULT 0,
    error VARCHAR(255) NULL,
    created_at TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP,
    finished_at TIMESTAMP NULL,
    UNIQUE KEY uq_backups_filename (filename),
    KEY idx_backups_status (status)
) ENGINE=InnoDB DEFAULT CHARSET=utf8mb4;
