"""설치 파일의 실행 파일에 든 Rust 라이브러리의 라이선스 고지를 모은다.

    python desktop/scripts/rust-licenses.py <출력 폴더>

전문이 없거나 처음 보는 라이선스가 있으면 실패한다. 고지가 빠진 설치 파일을 배포하지 않기 위해서다.
"""

import json
import re
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
TEXTS = ROOT / "desktop/app/licenses/crates"
# 설치 파일은 윈도우 x64 용만 있다. 다른 OS 에서 돌려도 같은 목록이 나오게 고정한다
TARGET = "x86_64-pc-windows-msvc"
# collect-sidecars.py 가 서버를 빌드하는 기능과 같아야 한다
BUILDS = [
    ("Cargo.toml", "ainoto", ["--no-default-features", "--features", "sqlite"]),
    ("desktop/Cargo.toml", "ainoto-desk", []),
]
# 여기에 없는 라이선스는 조건을 읽고, 지킬 수 있을 때만 더한다
KNOWN = {
    "0BSD", "Apache-2.0", "BSD-2-Clause", "BSD-3-Clause", "BSL-1.0", "CC0-1.0", "CDLA-Permissive-2.0",
    "ISC", "MIT", "MIT-0", "MPL-2.0", "Unicode-3.0", "Unlicense", "Zlib",
}
# 패키지에 전문을 넣지 않은 크레이트 → 같은 저장소(selectors 는 같은 MPL-2.0)의 전문이 든 크레이트
SAME_AS = {
    "alloc-stdlib": "alloc-no-stdlib",
    "selectors": "cssparser",
    "tower-sessions-core": "tower-sessions",
    "tower-sessions-memory-store": "tower-sessions",
    "webview2-com-sys": "webview2-com",
}
LICENSE = re.compile(r"(licen[sc]e|copying|copyright|unlicense)", re.I)
NOTICE = re.compile(r"(notice|patents)", re.I)
CODE = {".rs", ".c", ".h", ".py", ".toml", ".json", ".html", ".js"}

HEAD = """\
AINoto Desk 에 든 Rust 라이브러리의 라이선스 고지

ainoto-desk.exe, ainoto.exe, ainoto-install.exe, ainoto-restore.exe 에 든 라이브러리입니다.
라이선스를 고를 수 있는 라이브러리도 함께 온 전문을 모두 실었습니다.
각 라이브러리의 소스는 https://crates.io/crates/<이름>/<버전> 에서 받을 수 있습니다.
MPL-2.0 라이브러리는 고치지 않고 그대로 썼습니다.
Rust 표준 라이브러리의 고지는 Rust-library-COPYRIGHT.html 에 있습니다.
"""

def output(*cmd):
    return subprocess.run(cmd, cwd=ROOT, check=True, stdout=subprocess.PIPE, encoding="utf-8").stdout

def linked(manifest, root, features):
    """실행 파일에 들어가는 외부 크레이트. 빌드 때만 쓰는 것과 매크로는 뺀다."""
    meta = json.loads(output(
        "cargo", "metadata", "--locked", "--format-version=1",
        "--filter-platform", TARGET, "--manifest-path", manifest, *features,
    ))
    packages = {p["id"]: p for p in meta["packages"]}
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    todo = [i for i in meta["workspace_members"] if packages[i]["name"] == root]
    seen = set()
    while todo:
        current = todo.pop()
        if current in seen:
            continue
        seen.add(current)
        for dep in nodes[current]["deps"]:
            macro = any("proc-macro" in t["kind"] for t in packages[dep["pkg"]]["targets"])
            if not macro and any(k["kind"] is None for k in dep["dep_kinds"]):
                todo.append(dep["pkg"])
    return [packages[i] for i in seen if packages[i]["source"]]

def texts(package):
    """크레이트에 든 라이선스·고지 전문. 함께 묶인 C 코드의 것은 하위 폴더에 있다."""
    folder = Path(package["manifest_path"]).parent
    # 이름이 LICENSES 인 폴더 안의 파일은 MIT.txt 처럼 이름만으로 알 수 없다
    files = [
        path for path in sorted(folder.rglob("*"))
        if path.is_file() and path.suffix.lower() not in CODE
        and any(LICENSE.match(part) or NOTICE.match(part) for part in path.relative_to(folder).parts)
    ]
    if package["license_file"]:
        files.append((folder / package["license_file"]).resolve())
    if package["source"].startswith("git+"):
        # git 의존성은 전문이 저장소 맨 위에 있다
        files += [path for parent in list(folder.parents)[:2] for path in sorted(parent.glob("LICENSE*"))]
    own = TEXTS / f"{package['name']}.txt"
    if own.is_file():
        files.append(own)
    has_license = any(not NOTICE.match(path.name) for path in files)
    found = [path.read_text(encoding="utf-8", errors="replace").strip() for path in dict.fromkeys(files)]
    return [text for text in found if text], has_license

def main():
    if len(sys.argv) != 2:
        sys.exit(__doc__)
    out = Path(sys.argv[1])

    crates = {}
    for manifest, root, features in BUILDS:
        for package in linked(manifest, root, features):
            crates[package["name"], package["version"]] = package

    problems = []
    names = {}
    for (name, version), package in sorted(crates.items()):
        ids = set(re.findall(r"[\w.+-]+", package["license"] or "")) - {"AND", "OR", "WITH"}
        if not ids or ids - KNOWN:
            problems.append(f"{name} {version}: 확인하지 않은 라이선스 {package['license']}")
        found, has_license = texts(package)
        if not has_license and name in SAME_AS:
            for other in (p for key, p in crates.items() if key[0] == SAME_AS[name]):
                more, has_license = texts(other)
                found += more
        if not has_license:
            problems.append(f"{name} {version}: 라이선스 전문이 없음 ({package['repository']})")
        for text in found:
            # 줄바꿈만 다른 같은 전문은 한 번만 싣는다
            names.setdefault(" ".join(text.split()), (text, []))[1].append(f"{name} {version}")
    if problems:
        sys.exit("\n".join(problems))

    rule = "=" * 80
    parts = [HEAD, rule, "목록", rule]
    parts += [f"{name} {version}: {package['license']}" for (name, version), package in sorted(crates.items())]
    for text, users in names.values():
        parts += ["", rule, ", ".join(dict.fromkeys(users)), rule, "", text]
    out.mkdir(parents=True, exist_ok=True)
    (out / "Rust-licenses.txt").write_text("\n".join(parts) + "\n", encoding="utf-8")

    std = Path(output("rustc", "--print", "sysroot").strip()) / "share/doc/rust/COPYRIGHT-library.html"
    shutil.copyfile(std, out / "Rust-library-COPYRIGHT.html")
    print(f"라이선스 고지: 크레이트 {len(crates)}개, 전문 {len(names)}개")

if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")
    main()
