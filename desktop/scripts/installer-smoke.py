"""설치 파일로 설치 → 서버 기동 → 업그레이드 → 제거 → 데이터까지 제거를 확인한다. 윈도우 CI 전용.

    python desktop/scripts/installer-smoke.py <설치 파일>

진짜 사용자 폴더의 데이터를 지우는 시험이므로 CI 가 아니거나 이미 데이터가 있으면 돌리지 않는다.
"""

import os
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LOCAL = Path(os.environ.get("LOCALAPPDATA", ""))
DATA = LOCAL / "AINoto"
KEEP = DATA / "data" / "keep.txt"
SHORTCUTS = [
    Path(os.environ.get("APPDATA", "")) / "Microsoft/Windows/Start Menu/Programs/AINoto Desk.lnk",
    Path(os.environ.get("USERPROFILE", "")) / "Desktop/AINoto Desk.lnk",
]
EXES = ["ainoto-desk.exe", "ainoto.exe", "ainoto-install.exe", "ainoto-restore.exe"]
LICENSES = [
    "NOTICE.txt",
    "AINoto-LICENSE.txt",
    "GPL-3.0.txt",
    "Rust-licenses.txt",
    "Rust-library-COPYRIGHT.html",
    "TinyMCE-license.md",
    "TinyMCE-notices.txt",
    "LICENSE-Pretendard.txt",
    "LICENSE-NotoSerifKR.txt",
    "LICENSE-IBMPlexMono.txt",
]


def expect(ok, what):
    if not ok:
        sys.exit(f"실패: {what}")
    print(f"확인: {what}", flush=True)


def wait_until(check, what, timeout=60):
    end = time.monotonic() + timeout
    while not check() and time.monotonic() < end:
        time.sleep(0.5)
    expect(check(), what)


def install(setup, app):
    # NSIS 는 /D 를 마지막에, 공백이 있어도 따옴표 없이 받는다
    subprocess.run(f'"{setup}" /S /D={app}', check=True, timeout=300)
    expect(all((app / name).is_file() for name in EXES), "실행 파일이 설치됨")


def uninstaller_is_running():
    tasks = subprocess.run(["tasklist", "/fo", "csv", "/nh"], check=True, stdout=subprocess.PIPE).stdout
    return b'"un_' in tasks.lower()


def uninstall(app, *args):
    # 제거 프로그램은 임시 폴더에 자신을 Un_A.exe 같은 이름으로 복사해 이어서 실행한다.
    # uninstall.exe 를 지운 뒤에 바로가기와 데이터를 다루므로 그 프로세스가 끝날 때까지 기다려야 한다
    subprocess.run([app / "uninstall.exe", "/S", *args], check=True, timeout=60)
    wait_until(lambda: not (app / "uninstall.exe").exists(), "앱이 제거됨")
    wait_until(lambda: not uninstaller_is_running(), "제거 프로그램이 끝남")


def main():
    setup = Path(sys.argv[1]).resolve()
    if os.name != "nt" or os.environ.get("CI") != "true":
        sys.exit("윈도우 CI 에서만 돌린다")
    if DATA.exists():
        sys.exit(f"이미 데이터가 있어 돌리지 않는다: {DATA}")

    with tempfile.TemporaryDirectory(prefix="desk-", ignore_cleanup_errors=True) as temp:
        # 러너의 임시 폴더는 짧은 이름(RUNNER~1)이라 바로가기에 적힌 경로와 달라진다
        app = Path(temp).resolve() / "홍 길동" / "AINoto Desk"
        install(setup, app)
        expect(all((app / "licenses" / name).is_file() for name in LICENSES), "라이선스 고지가 설치됨")
        expect(all(path.is_file() for path in SHORTCUTS), "시작 메뉴·바탕화면 바로가기")
        for name in EXES:
            code = (app / name).read_bytes().lower()
            expect(b"vcruntime140" not in code and b"msvcp140" not in code, f"{name}: VC++ 재배포 패키지 불필요")
        subprocess.run([sys.executable, ROOT / "scripts/desk-smoke.py", app], check=True, timeout=300)

        KEEP.parent.mkdir(parents=True)
        KEEP.write_text("그대로", encoding="utf-8")
        desk = subprocess.Popen([app / "ainoto-desk.exe", "--hidden"])
        time.sleep(8)
        expect(desk.poll() is None, "설치한 Desk 가 떠 있음")
        install(setup, app)
        expect(desk.poll() is not None, "업그레이드가 실행 중인 Desk 를 끝냄")
        expect(KEEP.read_text(encoding="utf-8") == "그대로", "업그레이드 뒤 데이터가 그대로")

        uninstall(app)
        left = [str(path) for path in SHORTCUTS if path.exists()]
        expect(not left, f"바로가기가 지워짐 {left or ''}")
        expect(KEEP.read_text(encoding="utf-8") == "그대로", "제거해도 데이터가 남음")

        install(setup, app)
        uninstall(app, "/DELETEAPPDATA")
        expect(not DATA.exists(), "데이터까지 지우기를 고르면 지워짐")
    print("설치 파일 확인 통과")


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")
    main()
