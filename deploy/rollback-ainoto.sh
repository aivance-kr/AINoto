#!/usr/bin/env bash
# 직전 정상 바이너리(bin/previous)로 되돌린다. 절차 설명: docs/upgrade.md
# 배포 계정으로 실행한다: bash deploy/rollback-ainoto.sh [--undo-migrations]
#   --undo-migrations  그 사이 마이그레이션을 내린다. 새 컬럼·표의 데이터는 사라진다
set -euo pipefail

cd "$(dirname "$0")/.."
# shellcheck source=deploy/common.sh
. deploy/common.sh

undo=false
case "${1:-}" in
  "") ;;
  --undo-migrations) undo=true ;;
  *) echo "사용법: bash deploy/rollback-ainoto.sh [--undo-migrations]" >&2; exit 2 ;;
esac

[ -x bin/previous/ainoto ] || { echo "ERROR: 되돌릴 바이너리(bin/previous/ainoto)가 없습니다" >&2; exit 1; }
prev="$(cat bin/previous/commit 2>/dev/null || true)"
cur="$(cat bin/commit 2>/dev/null || true)"
for c in "$prev" "$cur"; do
  git cat-file -e "$c^{commit}" 2>/dev/null || { echo "ERROR: 바이너리의 커밋 기록이 없어 마이그레이션 차이를 알 수 없습니다. docs/upgrade.md 의 '수동 롤백' 을 따르세요" >&2; exit 1; }
done
[ "$prev" != "$cur" ] || { echo "ERROR: 이미 보관된 바이너리와 같은 버전입니다" >&2; exit 1; }

case "$(get_env DATABASE_URL | tr -d "\"'")" in
  postgres*) dir=migrations-postgres ;;
  sqlite*) dir=migrations-sqlite ;;
  *) dir=migrations ;;
esac

count=0
breaking=()
while IFS= read -r f; do
  [ -n "$f" ] || continue
  count=$((count + 1))
  first="$(git show "$cur:$f" | sed -n 1p)"
  case "$first" in "-- 비호환:"*) breaking+=("$(basename "$f") ${first#-- }") ;; esac
done < <(git diff --diff-filter=A --name-only "$prev" "$cur" -- "$dir/*.up.sql")

echo "▶ 롤백: $(git rev-parse --short "$cur") → $(git rev-parse --short "$prev") (그 사이 마이그레이션 ${count}개)"

if [ "${#breaking[@]}" -gt 0 ] && ! $undo; then
  echo "ERROR: 직전 버전이 지금 스키마에서 돌지 못합니다:" >&2
  printf '   - %s\n' "${breaking[@]}" >&2
  echo "       마이그레이션까지 내리려면 docs/upgrade.md 를 읽고 --undo-migrations 를 붙이세요. 아무것도 바꾸지 않았습니다" >&2
  exit 1
fi

if $undo && [ "$count" -gt 0 ]; then
  echo "▶ 마이그레이션 ${count}개 내리기"
  systemctl --user stop ainoto
  stopped="서비스는 멈춘 상태입니다. docs/upgrade.md 의 '수동 롤백' 을 따르세요"
  # 새 버전이 적용 도중에 죽었을 수 있다. 전부 적용된 상태로 맞춰야 개수만큼 내려도 옛 마이그레이션을 건드리지 않는다.
  # 두 명령은 DB 접속에 실패해도 종료 코드가 0 이라 출력으로 판정한다
  out="$(AUTO_MIGRATE=false bin/ainoto migrate 2>&1 || true)"
  case "$out" in *"✅"*) ;; *) echo "$out" >&2; echo "ERROR: 마이그레이션 상태를 맞추지 못했습니다. $stopped" >&2; exit 1 ;; esac
  for _ in $(seq 1 "$count"); do
    out="$(AUTO_MIGRATE=false bin/ainoto migrate:rollback 2>&1 || true)"
    echo "$out"
    case "$out" in *"✅"*) ;; *) echo "ERROR: 마이그레이션을 내리지 못했습니다. $stopped" >&2; exit 1 ;; esac
  done
fi

for name in ainoto ainoto-restore; do
  [ -f "bin/previous/$name" ] || continue
  # 실행 중인 파일에는 쓸 수 없어 복사한 뒤 바꿔치기한다
  cp -p "bin/previous/$name" "bin/$name.new"
  mv -f "bin/$name.new" "bin/$name"
done
cp bin/previous/commit bin/commit

# 직전 바이너리는 DB 에 모르는 마이그레이션이 있으면 자동 적용 단계에서 기동을 거부한다
rm -f bin/rollback.env
if [ "$count" -gt 0 ] && ! $undo; then
  echo "AUTO_MIGRATE=false" > bin/rollback.env
fi

restart_and_wait || exit 1
echo "✅ 롤백 완료: $(git rev-parse --short "$prev"). 다음 배포 전까지 이 버전으로 돕니다"
