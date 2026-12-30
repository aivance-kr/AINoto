#!/usr/bin/env bash
# 러너가 보낸 ainoto 바이너리를 교체하고 서비스를 재시작한다. 컴파일하지 않는다.
# 배포 계정으로 실행한다: bash deploy/deploy-ainoto.sh
set -euo pipefail

cd "$(dirname "$0")/.."
root="$PWD"
app="$root"

[ -f "$app/.env" ] || { echo "ERROR: $app/.env 가 없습니다" >&2; exit 1; }

# 운영 필수 값 점검: 미설정이면 재시작하지 않는다(떠 있는 서비스를 부팅 실패로 죽이지 않기 위해).
# 값 채우기: bash deploy/setup-ainoto.sh
get_env() { sed -n "s/^$1=\(.*\)/\1/p" "$app/.env" | tail -n1; }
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

# 비대화형 SSH 에는 사용자 systemd 버스 경로가 없다
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"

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

echo "▶ 서비스 재시작"
systemctl --user daemon-reload
systemctl --user restart ainoto

port="$(sed -n 's/^APP_PORT=\([0-9]*\).*/\1/p' "$app/.env" | tail -n1)"
url="http://127.0.0.1:${port:-3000}/readyz"

echo "▶ 헬스체크: $url"
for _ in $(seq 1 30); do
  sleep 2
  # 포트를 다른 프로세스가 쓰고 있어도 통과하지 않도록 서비스 상태를 함께 본다
  if systemctl --user is-active --quiet ainoto && curl -fsS "$url" >/dev/null 2>&1; then
    echo "✅ 배포 완료: $(git rev-parse --short HEAD)"
    exit 0
  fi
done

echo "ERROR: 헬스체크 실패. 서버에서 journalctl --user -u ainoto 를 확인하세요" >&2
exit 1
