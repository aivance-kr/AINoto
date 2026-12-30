-- 마지막으로 사용한 TOTP 시간 스텝. 이 값 이하의 코드는 거부해 코드를 한 번만 쓰게 한다(RFC 6238 5.2).
ALTER TABLE admin_totp ADD COLUMN last_used_step BIGINT NULL DEFAULT NULL;
