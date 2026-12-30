-- 호환: 이미 NULL 을 허용하던 컬럼의 값만 비운다
-- Migration UP: 운영자 승인으로만 채워진 이메일 인증 시각을 비운다 (#103)
-- 메일로 인증하면 인증 토큰이 사용 처리되고, 재발송하면 이전 토큰이 사용 처리된다. 그래서 미사용 인증 토큰이
-- 남은 회원은 메일로 인증한 적이 없다. 토큰이 아예 없는 비밀번호 회원도 마찬가지다(토큰 발급 실패 뒤 승인).
-- 같은 이메일의 소셜이 연결됐거나 비밀번호가 없는 회원은 제공자가 이메일을 확인했으므로 두 번째 조건에서 뺀다.
-- 다른 이메일의 소셜은 로그인한 뒤 직접 연결한 것이라 이 이메일의 주인이라는 근거가 아니다.
-- 콜레이션이 비슷한 글자를 같게 보지 않도록 바이트로 비교한다.
-- updated_at 을 그대로 대입해 자동 갱신(ON UPDATE)을 막는다.
UPDATE users SET updated_at = updated_at, email_verified_at = NULL
WHERE email_verified_at IS NOT NULL
  AND (
    EXISTS (
      SELECT 1 FROM email_tokens t
      WHERE t.user_id = users.id AND t.kind = 'verify' AND t.used_at IS NULL
    )
    OR (
      role = 'member' AND password_hash <> ''
      AND NOT EXISTS (SELECT 1 FROM email_tokens t WHERE t.user_id = users.id AND t.kind = 'verify')
      AND NOT EXISTS (
        SELECT 1 FROM social_accounts s
        WHERE s.user_id = users.id AND CAST(LOWER(s.provider_email) AS BINARY) = CAST(LOWER(users.email) AS BINARY)
      )
    )
  );
