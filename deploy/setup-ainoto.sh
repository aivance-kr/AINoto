#!/usr/bin/env bash
# AINoto 서버 최초 설치. 배포 계정으로 실행한다: bash deploy/setup-ainoto.sh
# 여러 번 실행해도 안전하다(이미 된 단계는 건너뛴다).
#  1) .env 생성(없을 때만) + 운영 값 채움 + JWT_SECRET 자동 생성
#  2) DATABASE_URL·SMTP 가 비어 있으면 안내하고 멈춤 → 채우고 다시 실행
#     AUTO_MIGRATE=true 로 맞춤(.env.example 의 false 가 복사되면 테이블이 만들어지지 않는다)
#  3) systemd 사용자 서비스 등록 → 배포(deploy-ainoto.sh, 기동 시 마이그레이션 적용)
#  4) 첫 운영자 시드(ADMIN_SEED_EMAIL/PASSWORD 가 있을 때, 성공하면 비밀번호를 .env 에서 지움)
#  5) Apache vhost 를 root 소유 파일로 복사·반영(기존 심볼릭 링크는 교체. 비밀번호 없는 sudo 가 있을 때만, 없으면 명령을 출력)
# 전제: Deploy 워크플로가 한 번 실행되어 bin/ainoto 가 있어야 한다.
set -euo pipefail

cd "$(dirname "$0")/.."
root="$PWD"
app="$root"
env="$app/.env"

DOMAIN="${NOTO_DOMAIN:-noto.aivance.kr}"
PORT="${NOTO_PORT:-13041}"
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"

[ -x bin/ainoto ] || [ -f incoming/ainoto ] || { echo "ERROR: bin/ainoto 가 없습니다. Actions 에서 Deploy 워크플로를 먼저 실행하세요" >&2; exit 1; }

# KEY=VALUE 를 .env 에 설정한다(활성/주석 처리된 줄은 교체, 없으면 추가). 값에 / & | 가 없다고 가정한다.
set_env() {
  local key="$1" val="$2"
  # 활성 줄(KEY=...) 또는 값만 있는 주석 줄(# KEY=값)만 대상. 설명 문장 속 "# KEY=... 에서는" 같은 주석은 건드리지 않는다.
  if grep -qE "^(${key}=|# ?${key}=[^ ]*$)" "$env"; then
    sed -i.bak -E "s|^(${key}=.*\|# ?${key}=[^ ]*$)|${key}=${val}|" "$env" && rm -f "$env.bak"
  else
    printf '%s=%s\n' "$key" "$val" >> "$env"
  fi
}
get_env() { sed -n "s/^$1=\(.*\)/\1/p" "$env" | tail -n1; }

echo "▶ 1/5 .env"
new_env=0
if [ ! -f "$env" ]; then
  new_env=1
  cp "$app/.env.example" "$env"
  chmod 600 "$env"
  set_env APP_ENV production
  set_env APP_PORT "$PORT"
  set_env APP_BASE_URL "https://$DOMAIN"
  set_env SESSION_SECURE true
  set_env TRUST_PROXY true
  set_env FORCE_HTTPS true
  set_env FORCE_HTTPS_HOSTS "$DOMAIN"
  set_env JWT_SECRET "$(openssl rand -base64 48 | tr -d '/+=\n')"
  echo "  .env 생성: $env"
else
  echo "  .env 있음(기존 값 유지)"
fi

echo "▶ 2/5 필수 값 확인"
# 운영은 JWT_SECRET 32바이트 이상이 아니면 기동을 거부한다. 기본값·짧은 값이면 새로 만든다(첫 기동 전이라 안전).
if [ "$(get_env JWT_SECRET | wc -c | tr -d ' ')" -lt 33 ]; then
  set_env JWT_SECRET "$(openssl rand -base64 48 | tr -d '/+=\n')"
  echo "  JWT_SECRET 이 없거나 32바이트 미만이라 새로 생성했습니다"
fi
# 조회수 IP 해시 salt: 비었거나 기본값(change-me-in-production)이면 운영 기동을 거부한다. 새로 만든다.
case "$(get_env VIEW_HASH_SALT)" in
  ""|change-me-in-production)
    set_env VIEW_HASH_SALT "$(openssl rand -base64 48 | tr -d '/+=\n')"
    echo "  VIEW_HASH_SALT 가 없거나 기본값이라 새로 생성했습니다" ;;
esac
# 운영자 2단계 인증 시크릿 암호화 키(base64 32바이트). 없으면 운영 기동을 거부한다. 없을 때만 만든다.
# 한 번 만든 키는 바꾸지 말고 백업한다: 잃으면 기존 TOTP 를 복호화할 수 없다(복구 코드로만 로그인).
if [ -z "$(get_env TOTP_ENCRYPTION_KEY)" ]; then
  set_env TOTP_ENCRYPTION_KEY "$(openssl rand -base64 32)"
  echo "  TOTP_ENCRYPTION_KEY 가 없어 새로 생성했습니다. .env 를 안전한 곳에 백업하세요"
fi
# 운영은 서버 기동 때 마이그레이션이 적용돼야 한다. 예시 파일의 false 가 그대로 남아 있으면 켠다.
if [ "$(get_env AUTO_MIGRATE)" != "true" ]; then
  set_env AUTO_MIGRATE true
  echo "  AUTO_MIGRATE 를 true 로 설정했습니다"
fi
# 메일의 인증·재설정 링크가 이 값으로 만들어진다. 비었거나 로컬 주소면 받는 사람이 열 수 없으니 도메인으로 바꾼다.
case "$(get_env APP_BASE_URL)" in
  ""|*://127.0.0.1*|*://localhost*)
    set_env APP_BASE_URL "https://$DOMAIN"
    echo "  APP_BASE_URL 이 없거나 로컬 주소라 https://$DOMAIN 으로 설정했습니다" ;;
esac
missing=()
case "$(get_env DATABASE_URL)" in ""|*root:password@*) missing+=("DATABASE_URL (AINoto 전용 DB, 미리 생성)");; esac
[ -n "$(get_env BREVO_API_KEY)$(get_env SMTP_HOST)" ] || missing+=("BREVO_API_KEY (또는 SMTP_HOST)")
[ -n "$(get_env MAIL_FROM)$(get_env SMTP_FROM)" ] || missing+=("MAIL_FROM (또는 SMTP_FROM)")
# 첫 설치에서만 운영자 계정 값을 요구한다(시드 성공 후 비밀번호를 지우므로 재실행에서는 요구하지 않는다)
if [ "$new_env" = 1 ]; then
  [ -n "$(get_env ADMIN_SEED_EMAIL)" ] || missing+=("ADMIN_SEED_EMAIL (첫 운영자 이메일)")
  [ -n "$(get_env ADMIN_SEED_PASSWORD)" ] || missing+=("ADMIN_SEED_PASSWORD (8~72자)")
fi
if [ "${#missing[@]}" -gt 0 ]; then
  echo "  아래 값을 $env 에 채운 뒤 이 스크립트를 다시 실행하세요:" >&2
  printf '   - %s\n' "${missing[@]}" >&2
  exit 2
fi

echo "▶ 3/5 서비스 등록·배포"
# 유닛이 없거나 다른 체크아웃(예: 이전 ~/AILeno)을 가리키면 이 저장소 파일로 다시 링크한다
unit_link="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/ainoto.service"
if ! systemctl --user cat ainoto >/dev/null 2>&1 || [ "$(readlink "$unit_link" 2>/dev/null)" != "$root/deploy/ainoto.service" ]; then
  rm -f "$unit_link"
  systemctl --user link "$root/deploy/ainoto.service"
  systemctl --user daemon-reload
fi
systemctl --user enable ainoto >/dev/null 2>&1 || true
if [ "$(loginctl show-user "$USER" -p Linger --value 2>/dev/null)" != "yes" ]; then
  if sudo -n true 2>/dev/null; then
    sudo loginctl enable-linger "$USER"
  else
    echo "  참고: 로그아웃 후에도 서비스가 유지되려면 관리자가 'sudo loginctl enable-linger $USER' 를 실행해야 합니다"
  fi
fi
bash "$root/deploy/deploy-ainoto.sh"

echo "▶ 4/5 첫 운영자 시드"
if [ -n "$(get_env ADMIN_SEED_EMAIL)" ] && [ -n "$(get_env ADMIN_SEED_PASSWORD)" ]; then
  # 실패는 종료 코드로 판단하고, 건너뜀(이미 있는 이메일)은 시더가 찍는 문구로 구분한다.
  seed_rc=0
  seed_out="$(cd "$app" && "$root/bin/ainoto" db:seed AdminSeeder 2>&1)" || seed_rc=$?
  echo "$seed_out" | sed 's/^/  /'
  if [ "$seed_rc" -ne 0 ]; then
    echo "ERROR: 운영자 시드 실패(종료 코드 $seed_rc). 위 메시지를 확인하고 .env 를 고친 뒤 다시 실행하세요" >&2
    exit 1
  elif echo "$seed_out" | grep -q "운영자 계정 생성 완료"; then
    set_env ADMIN_SEED_PASSWORD ""
    echo "  .env 의 ADMIN_SEED_PASSWORD 를 지웠습니다"
  elif echo "$seed_out" | grep -q "이미 존재하는 이메일"; then
    # 기존 행이 운영자인지·이 비밀번호인지 알 수 없으므로 아무것도 바꾸지 않고, 비밀번호도 지우지 않는다.
    echo "ERROR: 이미 있는 이메일이라 시드가 변경하지 않았습니다. 그 계정이 role=admin 인지 확인하거나 다른 ADMIN_SEED_EMAIL 을 쓰세요" >&2
    exit 1
  else
    echo "ERROR: 운영자 시드 실패. 위 메시지를 확인하고 .env 를 고친 뒤 다시 실행하세요" >&2
    exit 1
  fi
else
  echo "  ADMIN_SEED_EMAIL/PASSWORD 가 비어 있어 건너뜁니다(이미 시드했다면 정상)"
fi

echo "▶ 5/5 Apache vhost ($DOMAIN)"
# 배포 계정이 쓸 수 있는 저장소 파일을 root 가 직접 읽지 않도록, 링크가 아니라 root 소유 복사본을 둔다.
vhost_src="$root/deploy/ainoto.apache.conf"
site="/etc/apache2/sites-available/$DOMAIN.conf"
print_vhost_cmds() {
  echo "    sudo install -m 644 -o root -g root $vhost_src $site"
  echo "    sudo a2ensite $DOMAIN && sudo apache2ctl configtest && sudo systemctl reload apache2"
}
if [ -e "$site" ] && [ ! -L "$site" ]; then
  if cmp -s "$vhost_src" "$site"; then
    echo "  이미 있음(저장소 원본과 같음): $site"
  else
    # 서버에서 직접 고친 내용일 수 있어 덮어쓰지 않는다
    echo "  이미 있지만 저장소 원본과 다릅니다: diff $site $vhost_src"
    echo "  저장소 원본으로 바꾸려면 관리자가 아래를 실행하세요:"
    print_vhost_cmds
  fi
elif sudo -n true 2>/dev/null; then
  if [ -L "$site" ]; then echo "  기존 심볼릭 링크를 root 소유 복사본으로 교체합니다: $site"; fi
  # install 은 대상이 링크면 링크 자체를 지우고 새 파일을 만든다(링크가 가리키던 파일은 그대로)
  sudo install -m 644 -o root -g root "$vhost_src" "$site"
  sudo a2ensite "$DOMAIN" >/dev/null
  sudo apache2ctl configtest
  sudo systemctl reload apache2
  echo "  반영 완료"
else
  if [ -L "$site" ]; then echo "  경고: $site 가 심볼릭 링크입니다. root 소유 복사본으로 교체해야 합니다"; fi
  echo "  비밀번호 없는 sudo 가 없어 건너뜁니다. 관리자가 아래를 실행하세요:"
  print_vhost_cmds
fi

echo "✅ 설치 완료. 확인: curl -fsS https://$DOMAIN/readyz"
