# shellcheck shell=bash
# 배포·롤백 스크립트가 함께 쓰는 함수. 저장소 루트에서 source 한다.
#
# bin/ 안의 상태 파일
#   commit        지금 놓인 바이너리의 커밋
#   healthy       그 바이너리가 헬스체크를 통과했다는 표시
#   previous/     직전 정상 바이너리(ainoto, ainoto-restore, commit)
#   rollback.env  롤백 중에만 있다. AUTO_MIGRATE=false 를 서비스에 넘긴다(ainoto.service)

get_env() { sed -n "s/^$1=\(.*\)/\1/p" .env | tail -n1; }

# 비대화형 SSH 에는 사용자 systemd 버스 경로가 없다
export XDG_RUNTIME_DIR="${XDG_RUNTIME_DIR:-/run/user/$(id -u)}"

# 서비스를 재시작하고 헬스체크를 기다린다. 통과하면 bin/healthy 를 남긴다.
restart_and_wait() {
  local port url
  rm -f bin/healthy
  echo "▶ 서비스 재시작"
  systemctl --user daemon-reload
  systemctl --user restart ainoto

  port="$(sed -n 's/^APP_PORT=\([0-9]*\).*/\1/p' .env | tail -n1)"
  url="http://127.0.0.1:${port:-3000}/readyz"
  echo "▶ 헬스체크: $url"
  for _ in $(seq 1 30); do
    sleep 2
    # 포트를 다른 프로세스가 쓰고 있어도 통과하지 않도록 서비스 상태를 함께 본다
    if systemctl --user is-active --quiet ainoto && curl -fsS "$url" >/dev/null 2>&1; then
      touch bin/healthy
      return 0
    fi
  done
  echo "ERROR: 헬스체크 실패. 서버에서 journalctl --user -u ainoto 를 확인하세요" >&2
  return 1
}
