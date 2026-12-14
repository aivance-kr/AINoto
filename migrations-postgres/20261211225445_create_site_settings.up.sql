-- 사이트 설정 (이슈 #153). 키-값. 값이 없는 키는 행을 두지 않는다
CREATE TABLE IF NOT EXISTS site_settings (
    setting_key VARCHAR(50) NOT NULL PRIMARY KEY,
    value TEXT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT CURRENT_TIMESTAMP
);
