#!/bin/sh
# 첫 실행이면 웹 인스톨러를 띄우고, 설치가 끝나면 이어서 서버를 시작한다.
# 인자를 주면 그 명령을 그대로 실행한다(예: ainoto-restore).
set -eu

if [ "$#" -gt 0 ]; then
    exec "$@"
fi

if [ ! -e .env ]; then
    ainoto-install --container --host 0.0.0.0 --port 3000
fi

exec ainoto serve
