"""Desk 앱이 실제로 뜨는지, 두 번째 실행이 바로 끝나는지 본다.

    python desktop/scripts/app-smoke.py desktop/target/debug/ainoto-desk
"""

import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path


def main():
    exe = str(Path(sys.argv[1]).resolve())
    with tempfile.TemporaryDirectory(prefix="ainoto-desk-", ignore_cleanup_errors=True) as data:
        env = {**os.environ, "AINOTO_DESK_DATA_DIR": data}
        first = subprocess.Popen([exe], env=env)
        try:
            time.sleep(8)
            if first.poll() is not None:
                sys.exit(f"Desk 가 바로 끝남: {first.returncode}")
            second = subprocess.run([exe], env=env, timeout=20)
            if second.returncode != 0:
                sys.exit(f"두 번째 실행의 종료 코드: {second.returncode}")
            time.sleep(1)
            if first.poll() is not None:
                sys.exit("두 번째 실행 뒤 첫 Desk 가 끝남")
        finally:
            first.kill()
            first.wait()
    print("Desk 실행 확인 통과")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
