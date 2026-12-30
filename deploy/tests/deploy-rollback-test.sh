#!/usr/bin/env bash
# 배포·롤백 스크립트 시험. 임시 저장소에서 가짜 systemctl·curl·바이너리로 돌린다.
# 실행: bash deploy/tests/deploy-rollback-test.sh
set -euo pipefail

src="$(cd "$(dirname "$0")/.." && pwd)"
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
mkdir -p "$tmp/fake" "$tmp/app/deploy" "$tmp/app/migrations"
app="$tmp/app"
export CALLS="$tmp/calls" HEALTH="$tmp/health" XDG_RUNTIME_DIR="$tmp"
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
# git 훅 안에서 실행돼도 바깥 저장소를 건드리지 않게 한다
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_PREFIX

printf '#!/bin/sh\necho "systemctl $*" >> "$CALLS"\n' > "$tmp/fake/systemctl"
printf '#!/bin/sh\n[ "$(cat "$HEALTH")" = ok ]\n' > "$tmp/fake/curl"
printf '#!/bin/sh\n:\n' > "$tmp/fake/sleep"
chmod +x "$tmp/fake/"*
export PATH="$tmp/fake:$PATH"

cp "$src"/*.sh "$app/deploy/"
cat > "$app/.env" <<'ENV'
DATABASE_URL=mysql://ainoto:pw@127.0.0.1/ainoto
JWT_SECRET=0123456789012345678901234567890123456789
VIEW_HASH_SALT=salt
TOTP_ENCRYPTION_KEY=01234567890123456789012345678901234567890123456789
SMTP_HOST=smtp.example.com
MAIL_FROM=a@example.com
APP_BASE_URL=https://noto.example.com
ENV
printf '/bin/\n/incoming/\n/.env\n/public/\n' > "$app/.gitignore"
cd "$app"
git init -q
git config user.email t@example.com
git config user.name t

fail() { echo "FAIL: $*" >&2; exit 1; }
eq() { [ "$1" = "$2" ] || fail "$3: 기대 '$2', 실제 '$1'"; }

# release <이름> [마이그레이션 버전] [첫 줄 주석]: 커밋하고 그 빌드를 incoming 에 놓는다
release() {
  echo "$1" > version
  if [ -n "${2:-}" ]; then
    printf '%s\nSELECT 1;\n' "${3:-}" > "migrations/$2_x.up.sql"
    echo 'SELECT 1;' > "migrations/$2_x.down.sql"
  fi
  git add -A && git commit -qm "$1"
  build "$1"
}
build() {
  mkdir -p incoming
  for n in ainoto ainoto-restore; do
    cat > "incoming/$n" <<BIN
#!/bin/sh
# build $1
echo "$1 $n \$*" >> "\$CALLS"
case "\$1" in
  migrate) echo "✅ 모든 마이그레이션이 최신 상태입니다." ;;
  migrate:rollback) [ -n "\${UNDO_FAIL:-}" ] || echo "✅ 마이그레이션 1 롤백 완료." ;;
esac
BIN
  done
}
running() { sed -n 's/^# build //p' "$1"; }
deploy() { : > "$CALLS"; bash deploy/deploy-ainoto.sh > "$tmp/out" 2>&1; }
rollback() { : > "$CALLS"; bash deploy/rollback-ainoto.sh "$@" > "$tmp/out" 2>&1; }

echo ok > "$HEALTH"

# 1) 첫 배포에는 되돌릴 것이 없다
release v1
deploy || fail "v1 배포"
[ ! -e bin/previous ] || fail "첫 배포인데 previous 가 있음"
if rollback; then fail "보관본 없이 롤백됨"; fi

# 2) 다음 배포는 직전 바이너리 두 개를 커밋과 함께 보관한다
v1="$(git rev-parse HEAD)"
release v2 20270101000000
deploy || fail "v2 배포"
eq "$(running bin/previous/ainoto)" v1 "보관본"
eq "$(running bin/previous/ainoto-restore)" v1 "restore 보관본"
eq "$(cat bin/previous/commit)" "$v1" "보관 커밋"

# 3) 같은 커밋 재배포·바이너리 없는 재실행은 보관본을 덮지 않는다
build v2; deploy || fail "v2 재배포"
deploy || fail "바이너리 없는 재실행"
eq "$(running bin/previous/ainoto)" v1 "재배포 뒤 보관본"

# 4) 호환 마이그레이션이면 스키마를 두고 자동 적용만 끈다
rollback || fail "호환 롤백: $(cat "$tmp/out")"
eq "$(running bin/ainoto)" v1 "롤백 뒤 바이너리"
eq "$(cat bin/rollback.env)" "AUTO_MIGRATE=false" "rollback.env"
if grep -q 'migrate' "$CALLS"; then fail "호환 롤백이 스키마를 건드림"; fi
deploy || fail "롤백 뒤 바이너리 없는 재실행"
[ -f bin/rollback.env ] || fail "재실행이 rollback.env 를 지움"

# 5) 새 배포는 자동 적용을 다시 켠다
release v3
deploy || fail "v3 배포"
[ ! -e bin/rollback.env ] || fail "새 배포 뒤 rollback.env 가 남음"
eq "$(running bin/previous/ainoto)" v1 "v3 의 보관본"

# 6) 헬스체크에 실패한 바이너리는 보관본이 되지 않는다
release v4
echo bad > "$HEALTH"
if deploy; then fail "헬스체크 실패인데 성공"; fi
grep -q 'rollback-ainoto.sh' "$tmp/out" || fail "롤백 안내가 없음"
release v5
if deploy; then fail "헬스체크 실패인데 성공"; fi
eq "$(running bin/previous/ainoto)" v3 "연속 실패 뒤 보관본"
echo ok > "$HEALTH"
rollback || fail "마이그레이션 없는 롤백"
eq "$(running bin/ainoto)" v3 "v3 로 롤백"
[ ! -e bin/rollback.env ] || fail "마이그레이션이 없는데 자동 적용을 끔"

# 7) 비호환 마이그레이션은 --undo-migrations 없이는 거부하고, 새 바이너리로 개수만큼 내린다
release v6 20270102000000 '-- 비호환: 컬럼 삭제'
release v7 20270103000000
deploy || fail "v7 배포"
if rollback; then fail "비호환인데 그냥 롤백됨"; fi
eq "$(running bin/ainoto)" v7 "거부 뒤 바이너리"
if grep -q 'stop' "$CALLS"; then fail "거부했는데 서비스를 멈춤"; fi
if UNDO_FAIL=1 rollback --undo-migrations; then fail "내리기 실패인데 계속함"; fi
eq "$(running bin/ainoto)" v7 "내리기 실패 뒤 바이너리"
rollback --undo-migrations || fail "비호환 롤백: $(cat "$tmp/out")"
eq "$(grep -c 'v7 ainoto migrate:rollback' "$CALLS")" 2 "내린 개수"
eq "$(running bin/ainoto)" v3 "비호환 롤백 뒤 바이너리"
[ ! -e bin/rollback.env ] || fail "스키마를 내렸는데 자동 적용을 끔"

echo "✅ 배포·롤백 스크립트 시험 통과"
