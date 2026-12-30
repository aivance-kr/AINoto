#!/usr/bin/env bash
# 러너가 보낸 ainoto 바이너리를 교체하고 서비스를 재시작한다. 컴파일하지 않는다.
# 배포 계정으로 실행한다: bash deploy/deploy-ainoto.sh
set -euo pipefail

cd "$(dirname "$0")/.."
root="$PWD"
app="$root"
# shellcheck source=deploy/common.sh
. deploy/common.sh

[ -f "$app/.env" ] || { echo "ERROR: $app/.env 가 없습니다" >&2; exit 1; }

# 운영 필수 값 점검: 미설정이면 재시작하지 않는다(떠 있는 서비스를 부팅 실패로 죽이지 않기 위해).
# 값 채우기: bash deploy/setup-ainoto.sh
bad=()
case "$(get_env DATABASE_URL)" in ""|*root:password@*) bad+=("DATABASE_URL");; esac
[ "$(get_env JWT_SECRET | wc -c | tr -d ' ')" -ge 33 ] || bad+=("JWT_SECRET(32바이트 이상)")
case "$(get_env VIEW_HASH_SALT)" in ""|change-me-in-production) bad+=("VIEW_HASH_SALT");; esac
[ "$(get_env TOTP_ENCRYPTION_KEY | wc -c | tr -d ' ')" -ge 45 ] || bad+=("TOTP_ENCRYPTION_KEY(base64 32바이트)")
[ -n "$(get_env BREVO_API_KEY)$(get_env SMTP_HOST)" ] || bad+=("BREVO_API_KEY 또는 SMTP_HOST")
[ -n "$(get_env MAIL_FROM)$(get_env SMTP_FROM)" ] || bad+=("MAIL_FROM 또는 SMTP_FROM")
case "$(get_env APP_BASE_URL)" in ""|*://127.0.0.1*|*://localhost*) bad+=("APP_BASE_URL(메일 링크용 서비스 주소)");; esac
if [ "${#bad[@]}" -gt 0 ]; then
  echo "ERROR: $app/.env 에 설정이 필요합니다: ${bad[*]}" >&2
  echo "       서버에서 'bash deploy/setup-ainoto.sh' 를 실행해 안내에 따라 채우세요. 재시작은 건너뜁니다" >&2
  exit 1
fi

# 새 바이너리가 오면 지금 것을 bin/previous 로 옮겨 둔다(rollback-ainoto.sh 가 되돌린다).
# 같은 커밋의 재배포나 헬스체크에 실패한 바이너리는 정상 보관본을 덮지 않는다.
head="$(git rev-parse HEAD)"
if [ -f incoming/ainoto ]; then
  mkdir -p bin
  # 커밋 기록이 생기기 전에 배포된 서버는 직전 git reset 이 남긴 ORIG_HEAD 를 쓴다
  cur="$(cat bin/commit 2>/dev/null || git rev-parse -q --verify ORIG_HEAD || true)"
  if [ -f bin/ainoto ] && [ "$cur" != "$head" ] && { [ -f bin/healthy ] || [ ! -d bin/previous ]; }; then
    rm -rf bin/previous.new
    mkdir bin/previous.new
    for name in ainoto ainoto-restore; do
      if [ -f "bin/$name" ]; then cp -p "bin/$name" bin/previous.new/; fi
    done
    echo "$cur" > bin/previous.new/commit
    rm -rf bin/previous
    mv bin/previous.new bin/previous
    echo "▶ 직전 바이너리 보관: bin/previous (${cur:-커밋 모름})"
  fi
  echo "$head" > bin/commit
  rm -f bin/healthy bin/rollback.env
fi

# ainoto-restore 는 복원·복원 리허설용 CLI(docs/backup.md). 서버와 같은 빌드여야 마이그레이션 버전이 맞는다
for name in ainoto ainoto-restore; do
  if [ -f "incoming/$name" ]; then
    mkdir -p bin
    chmod 755 "incoming/$name"
    mv -f "incoming/$name" "bin/$name"
  fi
done
[ -x bin/ainoto ] || { echo "ERROR: bin/ainoto 가 없습니다. Deploy 워크플로를 먼저 실행하세요" >&2; exit 1; }

# 업로드 폴더는 서비스 작업 디렉터리(저장소 루트) 기준
mkdir -p "$app/public/uploads"

if ! restart_and_wait; then
  if [ -x bin/previous/ainoto ]; then
    echo "       직전 버전으로 되돌리기: bash $root/deploy/rollback-ainoto.sh (docs/upgrade.md)" >&2
  fi
  exit 1
fi
echo "✅ 배포 완료: $(git rev-parse --short HEAD)"
