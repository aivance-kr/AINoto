-- 호환: 이미 NULL 을 허용하던 컬럼의 값만 비운다
-- Migration UP: 운영자 승인으로만 채워진 이메일 인증 시각을 비운다 (#103)
-- 메일로 인증하면 인증 토큰이 사용 처리되고, 재발송하면 이전 토큰이 사용 처리된다. 그래서 미사용 인증 토큰이
-- 남은 회원은 메일로 인증한 적이 없다. 소셜 가입 회원은 인증 토큰이 없어 대상이 아니다.
-- updated_at 을 그대로 대입해 자동 갱신(ON UPDATE)을 막는다.
UPDATE users SET updated_at = updated_at, email_verified_at = NULL
WHERE email_verified_at IS NOT NULL
  AND EXISTS (
    SELECT 1 FROM email_tokens t
    WHERE t.user_id = users.id AND t.kind = 'verify' AND t.used_at IS NULL
  );
