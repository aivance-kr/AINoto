"""AINoto Desk 스모크: 빈 데이터 디렉터리에서 설치 → 서버 기동 → /readyz → 정상 종료를 확인한다.

사용: python scripts/desk-smoke.py <바이너리 디렉터리>   (예: target/debug)

빌드: CARGO_PROFILE_DEV_DEBUG_ASSERTIONS=false cargo build --no-default-features --features sqlite --bins
(이 값이 없는 디버그 빌드는 화면 파일을 작업 디렉터리에서 찾으므로 실패한다. 릴리즈 빌드는 그냥 된다)
표준 라이브러리만 쓴다.
"""

import os
import re
import secrets
import signal
import socket
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

WINDOWS = os.name == "nt"
EXE = ".exe" if WINDOWS else ""
CREATE_NO_WINDOW = 0x08000000

# 대상 프로세스의 콘솔에 붙어 Ctrl+C 를 보낸다. 자기 콘솔을 떼어야 하므로 별도 프로세스로 실행한다.
SEND_CTRL_C = """
import ctypes, sys, time
k = ctypes.WinDLL("kernel32", use_last_error=True)
k.FreeConsole()
if not k.AttachConsole(int(sys.argv[1])):
    sys.exit(f"AttachConsole 실패: {ctypes.get_last_error()}")
k.SetConsoleCtrlHandler(None, True)
if not k.GenerateConsoleCtrlEvent(0, 0):
    sys.exit(f"GenerateConsoleCtrlEvent 실패: {ctypes.get_last_error()}")
time.sleep(1)
"""


class Child:
    """출력을 모으면서 자식 프로세스를 실행한다."""

    def __init__(self, args, cwd, env=None):
        self.name = Path(args[0]).name
        self.lines = []
        self.proc = subprocess.Popen(
            args,
            cwd=cwd,
            env={**os.environ, **(env or {})},
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.STDOUT,
            encoding="utf-8",
            errors="replace",
            # Desk 처럼 창 없이 자기 콘솔을 갖게 한다
            creationflags=CREATE_NO_WINDOW if WINDOWS else 0,
        )
        self.reader = threading.Thread(target=self._read, daemon=True)
        self.reader.start()

    def _read(self):
        for line in self.proc.stdout:
            self.lines.append(line.rstrip())

    def output(self):
        return "\n".join(self.lines)

    def wait_for(self, what, check, timeout=60):
        """`check` 가 참인 값을 돌려줄 때까지 기다린다. 자식이 먼저 끝나면 실패한다."""
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            result = check()
            if result:
                return result
            if self.proc.poll() is not None:
                raise SystemExit(f"{self.name} 이 먼저 종료됨({self.proc.returncode}): {what}")
            time.sleep(0.2)
        raise SystemExit(f"{self.name} 시간 초과: {what}")

    def wait_exit(self, timeout=30):
        code = self.proc.wait(timeout)
        self.reader.join(5)
        if code != 0:
            raise SystemExit(f"{self.name} 종료 코드 {code}")

    def stop(self):
        """강제 종료가 아니라 정상 종료를 요청한다."""
        if WINDOWS:
            subprocess.run([sys.executable, "-c", SEND_CTRL_C, str(self.proc.pid)], check=True)
        else:
            self.proc.send_signal(signal.SIGTERM)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def http(url, form=None):
    data = urllib.parse.urlencode(form).encode() if form else None
    try:
        with urllib.request.urlopen(url, data, timeout=30) as r:
            return r.status, r.read().decode("utf-8")
    except urllib.error.HTTPError as e:
        return e.code, e.read().decode("utf-8")
    except (urllib.error.URLError, ConnectionError):
        return 0, ""


def install(bin_dir, data, children):
    port = free_port()
    app = Child([str(bin_dir / f"ainoto-install{EXE}"), "--port", str(port)], data)
    children.append(app)
    code = app.wait_for("설치 코드", lambda: re.search(r"설치 코드: (\w+)", app.output())).group(1)
    password = "Smoke-" + secrets.token_hex(8)
    status, html = http(
        f"http://127.0.0.1:{port}/setup",
        {
            "code": code,
            "app_name": "스모크",
            "app_env": "desktop",
            "base_url": f"http://127.0.0.1:{port}",
            "app_host": "127.0.0.1",
            "app_port": str(port),
            "db_path": "storage/ainoto.db",
            "board_name": "자유게시판",
            "admin_email": "admin@example.com",
            "admin_password": password,
            "admin_password_confirm": password,
            # 데스크톱 프로필은 메일 없이 설치·기동할 수 있어야 한다
            "mail_driver": "",
        },
    )
    if status != 200:
        errors = re.findall(r"<li>(.*?)</li>", html)
        raise SystemExit(f"설치 실패 {status}: {errors}")
    app.wait_exit()
    for path in (".env", "storage/ainoto.db"):
        if not (data / path).is_file():
            raise SystemExit(f"설치 뒤 {path} 가 없음")
    print("OK 설치: --container 없이 설치 후 스스로 종료")


def serve(bin_dir, data, children):
    # .env 의 포트와 다른 값을 넣어 환경변수가 우선하는 것도 함께 확인한다
    port = free_port()
    env = {"APP_HOST": "127.0.0.1", "APP_PORT": str(port)}
    app = Child([str(bin_dir / f"ainoto{EXE}"), "serve"], data, env)
    children.append(app)
    base = f"http://127.0.0.1:{port}"
    app.wait_for("/readyz 200", lambda: http(f"{base}/readyz")[0] == 200)
    print("OK 서버: /readyz 200, APP_PORT 환경변수 우선")
    status, _ = http(f"{base}/admin/login")
    if status != 200:
        raise SystemExit(f"/admin/login 응답 {status}")
    print("OK 서버: /admin/login 200")
    status, html = http(f"{base}/register")
    if status != 200 or "운영자가 승인" not in html:
        raise SystemExit(f"/register 에 운영자 승인 안내가 없음({status})")
    print("OK 서버: 메일 없이 가입 신청 화면 표시")
    app.stop()
    app.wait_exit()
    if "서버 종료 완료" not in app.output():
        raise SystemExit("정상 종료 로그가 없음")
    print("OK 종료: 신호를 받아 정상 종료")


def main():
    bin_dir = Path(sys.argv[1]).resolve()
    if WINDOWS:
        import ctypes

        # Ctrl+C 무시 설정은 자식에게 상속된다. 러너가 켜 두었을 수 있어 되돌린다
        ctypes.windll.kernel32.SetConsoleCtrlHandler(None, False)
    children = []
    with tempfile.TemporaryDirectory(prefix="ainoto-smoke-", ignore_cleanup_errors=True) as tmp:
        # 한글·공백이 있는 경로(윈도우 사용자 이름)에서도 동작해야 한다
        data = Path(tmp) / "홍 길동" / "data"
        data.mkdir(parents=True)
        try:
            install(bin_dir, data, children)
            serve(bin_dir, data, children)
            # 뒤에 명령을 붙이면 설치된 데이터 디렉터리로 이어서 실행한다(desktop/ 의 감독 테스트)
            if len(sys.argv) > 2:
                dirs = {"AINOTO_DESK_BIN_DIR": str(bin_dir), "AINOTO_DESK_DATA_DIR": str(data)}
                subprocess.run(sys.argv[2:], check=True, env={**os.environ, **dirs})
        except BaseException:
            for c in children:
                # 설치 코드는 이 실행에서만 쓰는 값이라 그대로 남겨도 된다
                print(f"--- {c.name}\n{c.output()}", file=sys.stderr)
            raise
        finally:
            for c in children:
                if c.proc.poll() is None:
                    c.proc.kill()
    print("스모크 통과")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")
    main()
