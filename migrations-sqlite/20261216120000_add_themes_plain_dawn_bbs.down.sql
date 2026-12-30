-- Migration DOWN: 내장 테마 3종 제거
DELETE FROM themes WHERE slug IN ('plain', 'dawn', 'bbs');
