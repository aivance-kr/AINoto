-- Migration UP: 기본 활성 테마를 plain(백지)으로 (#258). 신규·기존 설치 모두 plain 1행만 활성
UPDATE themes SET active = FALSE;
UPDATE themes SET active = TRUE WHERE slug = 'plain';
