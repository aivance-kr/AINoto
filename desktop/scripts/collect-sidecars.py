"""Desk 에 함께 넣을 서버 실행 파일 3종(SQLite 빌드)과 Rust 라이브러리의 라이선스 고지를 app/binaries/ 에 모은다.

    python desktop/scripts/collect-sidecars.py            # 배포용
    python desktop/scripts/collect-sidecars.py --debug    # 빠른 확인용

모은 뒤 윈도우의 desktop/app 에서 `cargo tauri build --config tauri.sidecar.conf.json` 을 실행하면
설치 파일이 desktop/target/release/bundle/nsis/ 에 생긴다.
"""

import json
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "desktop" / "app" / "binaries"
NAMES = {"ainoto", "ainoto-install", "ainoto-restore"}


def output(*cmd):
    return subprocess.run(cmd, cwd=ROOT, check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout


def main():
    args = ["--locked", "--no-default-features", "--features", "sqlite", "--message-format=json"]
    for name in sorted(NAMES):
        args += ["--bin", name]
    if "--debug" not in sys.argv[1:]:
        args.append("--release")
    # 산출물 위치를 짐작하지 않고 cargo 가 알려 준 경로를 쓴다
    built = {}
    for line in output("cargo", "build", *args).splitlines():
        message = json.loads(line)
        if message.get("executable") and message["target"]["name"] in NAMES:
            built[message["target"]["name"]] = Path(message["executable"])
    if built.keys() != NAMES:
        sys.exit(f"빌드되지 않은 실행 파일: {NAMES - built.keys()}")

    # Tauri 는 `이름-타깃` 형식의 파일을 찾는다
    target = output("rustc", "--print", "host-tuple").strip()
    shutil.rmtree(OUT, ignore_errors=True)
    OUT.mkdir(parents=True)
    for name, path in sorted(built.items()):
        dest = OUT / f"{name}-{target}{path.suffix}"
        shutil.copy2(path, dest)
        print(dest.relative_to(ROOT).as_posix(), flush=True)
    subprocess.run([sys.executable, ROOT / "desktop/scripts/rust-licenses.py", OUT / "licenses"], check=True)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
