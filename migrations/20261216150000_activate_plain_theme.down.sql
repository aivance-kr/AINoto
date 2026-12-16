-- Migration DOWN: 활성 테마를 default 로 복원
UPDATE themes SET active = 0;
UPDATE themes SET active = 1 WHERE slug = 'default';
