#!/usr/bin/env bash
# ainoto 읽기 경로 성능 측정 (ApacheBench). 서버를 미리 띄워 둔다: cd apps/ainoto && cargo run --release
# 사용: scripts/bench-ainoto.sh [요청수=2000] [동시성=50] [SLUG=free]
set -euo pipefail
command -v ab >/dev/null || { echo "ab(ApacheBench) 필요"; exit 1; }
URL="${AINOTO_URL:-http://127.0.0.1:3000}"
N="${1:-2000}"; C="${2:-50}"; SLUG="${3:-free}"
# 워밍업: 첫 측정이 콜드 상태(DB 버퍼·커넥션 풀·템플릿 캐시)로 왜곡되는 것을 막는다 (#107)
for path in "/b/$SLUG" "/login"; do ab -q -n 300 -c 10 "$URL$path" >/dev/null; done
for path in "/b/$SLUG" "/b/$SLUG?q=test&field=title" "/login" "/healthz"; do
  echo "== GET $path (n=$N c=$C)"
  ab -q -n "$N" -c "$C" "$URL$path" | grep -E "Requests per second|Time per request|Failed requests|Non-2xx|99%"
done
