-- Migration DOWN: users (공용 함수는 이 마이그레이션이 만들었으므로 여기서, 테이블(트리거) 삭제 뒤에 제거)
DROP TABLE IF EXISTS users;
DROP FUNCTION IF EXISTS set_updated_at();
