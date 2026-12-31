"""Desk 릴리즈의 버전을 확인하고 릴리즈 노트를 만든다.

    python3 desktop/scripts/release-info.py version                 # Desk 버전
    python3 desktop/scripts/release-info.py tinymce                 # 함께 넣는 TinyMCE 버전
    python3 desktop/scripts/release-info.py check desk-v0.2.0-beta.1 # 태그가 릴리즈할 수 있는 것인지
    python3 desktop/scripts/release-info.py notes                   # 릴리즈 노트
"""

import re
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
REPO = "https://github.com/aivance-kr/AINoto"

NOTES = """\
윈도우 11 용 AINoto Desk {desk} 베타입니다. 설치 파일 하나로 내 PC 에 게시판을 띄웁니다.

| | 버전 |
|---|---|
| AINoto Desk | {desk} |
| 함께 든 AINoto | {server} |

## 설치

1. `AINoto-Desk-{desk}-x64-setup.exe` 를 내려받아 실행합니다. 관리자 권한은 필요 없습니다.
2. 아직 코드 서명이 없어 "Windows의 PC 보호" 화면이 뜹니다. [설치 안내]({repo}/blob/{tag}/docs/desk.md)를 보고 체크섬을 확인한 뒤 진행하세요.

이전 버전 위에 그대로 설치하면 됩니다. 게시판 데이터는 남습니다. 올리기 전에 백업을 만들어 두세요.

## 라이선스

- AINoto·AINoto Desk: Apache-2.0
- TinyMCE {tinymce}: GPL-3.0 조건으로 배포합니다. 소스는 아래 `tinymce-{tinymce}-source.tar.gz` 입니다.
- 글꼴(Pretendard, Noto Serif KR, IBM Plex Mono): SIL OFL 1.1
- Rust 라이브러리: 설치 폴더의 `licenses\\Rust-licenses.txt`
"""


def version(manifest, *keys):
    value = tomllib.loads((ROOT / manifest).read_text(encoding="utf-8"))
    for key in keys:
        value = value[key]
    return value


def desk():
    return version("desktop/Cargo.toml", "workspace", "package", "version")


def tinymce():
    head = (ROOT / "public/vendor/tinymce/tinymce.min.js").read_text(encoding="utf-8")[:200]
    return re.search(r"TinyMCE version ([\d.]+)", head)[1]


def check(tag):
    if tag != f"desk-v{desk()}":
        sys.exit(f"태그 {tag} 가 desktop/Cargo.toml 의 버전 {desk()} 과 다릅니다")
    # 정식 버전은 코드 서명을 붙인 뒤에 연다 (이슈 #113)
    if not re.fullmatch(r"\d+\.\d+\.\d+-beta\.\d+", desk()):
        sys.exit(f"코드 서명이 없어 베타(X.Y.Z-beta.N)만 릴리즈할 수 있습니다: {desk()}")


def main():
    match sys.argv[1:]:
        case ["version"]:
            print(desk())
        case ["tinymce"]:
            print(tinymce())
        case ["check", tag]:
            check(tag)
        case ["notes"]:
            server = version("Cargo.toml", "package", "version")
            tag = f"desk-v{desk()}"
            print(NOTES.format(desk=desk(), server=server, tinymce=tinymce(), tag=tag, repo=REPO), end="")
        case _:
            sys.exit(__doc__)


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    main()
