-- Migration DOWN: 활성 테마를 default 로 복원
UPDATE themes SET active = FALSE;
UPDATE themes SET active = TRUE WHERE slug = 'default';
