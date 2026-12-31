# 릴리즈

## 버전 규칙

- 태그는 `vMAJOR.MINOR.PATCH` 이고 `Cargo.toml` 의 `version` 과 같다. `main` 의 커밋에만 붙인다.
- 1.0 전까지는 다음을 따른다.
  - **minor**: 기능 추가, 최소 Rust 버전 인상, 운영자가 조치해야 하는 변경, 비호환 마이그레이션.
  - **patch**: 조치 없이 올릴 수 있는 수정.
- `main` 머지는 곧 운영 배포다. 태그와 릴리즈는 배포가 성공한 뒤 만든다.

## 테마·플러그인 breaking 기준

[테마 계약](theme-contract.md)과 [플러그인·웹훅 계약](plugin-contract.md)에 적힌 것만 해당한다. **어제까지 되던 테마·수신 서버·플러그인이 고치지 않으면 안 되는 변경**이 breaking 이다.

| 대상 | breaking | breaking 아님 |
|------|----------|---------------|
| 테마 패키지 | 받던 파일·크기·슬러그를 거부, 필수 파일 추가 | 허용 확장자 추가, 상한 올리기 |
| 템플릿 | `base.html` 의 블록·공통 값·include 경로를 없애거나 이름·의미를 바꿈 | 필수 항목이나 공통 값 추가, 화면 템플릿 변경 |
| CSS | 계약 변수·클래스를 없애거나 이름·용도를 바꿈 | 추가, 기본값 미세 조정, 계약에 없는 클래스 변경 |
| 웹훅 | 이벤트·필드를 없애거나 이름·형식·발행 조건을 좁힘, 서명 방식 변경 | 이벤트 추가, `data` 에 필드 추가, `text` 문구 변경 |
| 플러그인 | 슬롯 제거, 호출 규약(WIT) 변경, 상한 낮추기 | 슬롯 추가, 상한 올리기 |

- breaking 은 minor 에서만 한다. patch 에는 넣지 않는다.
- 할 수 있으면 한 minor 동안 옛것과 새것을 함께 두고, 먼저 릴리즈 노트에 없어질 것을 알린다.
- 보안 문제를 막으려면 예고 없이, patch 에서도 할 수 있다. 이유를 릴리즈 노트에 적는다.
- 커밋과 PR 제목에 `!` 를 붙인다(예: `✨ feat!: [theme] …`). 계약 문서도 같은 PR 에서 고친다.
- 계약 표와 코드가 어긋나면 `contract_tests` 가 실패한다. 표에서 줄을 지우거나 이름을 바꿔야 통과한다면 breaking 이다.

## 배포 산출물

**서버(`v*`)는 소스로만 배포한다. 미리 빌드한 실행 파일과 체크섬은 제공하지 않는다.** (2026-12-30 결정, #75) 윈도우 앱 AINoto Desk 만 설치 파일을 배포한다([아래](#ainoto-desk)).

- DB 종류(SQLite·MySQL·PostgreSQL)가 빌드 때 정해져 플랫폼 수만큼 조합이 늘어난다.
- 실행 파일에 TinyMCE(GPL)가 들어 있어 바이너리를 배포하면 GPL 조건을 함께 지켜야 한다.
- Docker 설치는 도구 준비 없이 소스에서 빌드한다. 사양이 낮은 서버에서는 빌드가 오래 걸린다.

빌드 때문에 설치를 포기한다는 문의가 들어오면 다시 검토한다.

## 절차

1. `feature/*` 에서 `Cargo.toml` 의 `version` 을 올리고 `cargo check` 로 `Cargo.lock` 을 맞춘다.
2. [upgrade.md](upgrade.md) 의 "버전별 안내" 맨 위에 새 구간을 적는다. 아래로 조치할 것을 찾는다(`v0.2.0` 은 직전 태그로 바꾼다).

   ```bash
   git fetch --tags origin
   git diff --stat v0.2.0 origin/dev -- migrations migrations-postgres migrations-sqlite .env.example deploy
   git diff v0.2.0 origin/dev -- Cargo.toml .env.example
   git log --oneline v0.2.0..origin/dev
   git diff v0.2.0 origin/dev -- docs/theme-contract.md docs/plugin-contract.md
   ```

3. 직전 버전으로 만든 DB 에 새 실행 파일을 올려 마이그레이션, `/readyz`, 로그인 화면을 확인한다.
4. `dev` 를 `main` 에 머지하고(merge commit) Deploy 워크플로가 성공했는지 본다.
5. 아래 틀로 릴리즈 노트를 쓰고 `main` 커밋에 태그와 릴리즈를 만든다.

## 릴리즈 노트 틀

해당 사항이 없어도 항목을 지우지 말고 "없음" 이라고 적는다.

```markdown
(한두 문장 요약. 조치가 필요한 변경이 있으면 여기서 먼저 알린다)

## ⚠️ 조치가 필요한 변경

## 테마·플러그인 호환성

(breaking 마다 한 줄: `[테마]`·`[웹훅]`·`[플러그인]` 무엇이 바뀌었나 → 무엇을 고치나. 있으면 위 "조치가 필요한 변경"에도 적는다)

## 변경 사항

## 마이그레이션

(개수, 파일 이름, 호환 여부)

## 업그레이드

(upgrade.md 의 해당 구간 링크)

## 알려진 제한
```

## AINoto Desk

윈도우 앱은 서버와 따로 `desk-v*` 태그로 릴리즈한다. 태그를 밀면 `desk-release.yml` 이 설치 파일을 만들고, 설치·업그레이드·제거를 시험한 뒤 체크섬과 함께 올린다.

- 버전은 `desktop/Cargo.toml` 의 `version` 이다. 함께 넣는 서버의 버전은 같은 커밋의 `Cargo.toml` 에서 읽는다.
- **코드 서명을 붙이기 전에는 베타(`X.Y.Z-beta.N`)만 낸다.** 다른 버전은 워크플로가 거절한다. 베타는 pre-release 로 올라가 서버 릴리즈의 "Latest" 를 바꾸지 않는다.
- TinyMCE 는 `ainoto.exe` 에 들어 있다. GPL 은 실행 파일을 받은 사람이 해당 소스도 받을 수 있게 하라고 요구하므로 같은 버전의 TinyMCE 소스를 릴리즈에 함께 올리고, GPL 전문과 고지를 설치 파일에 넣는다. TinyMCE 는 "GPL 2 이상"이고 Apache-2.0 은 GPL 3 과만 함께 쓸 수 있어 GPL 3 을 고른다.
- Rust 라이브러리의 라이선스 고지는 빌드할 때 `desktop/scripts/rust-licenses.py` 가 만든다. 전문이 없거나 처음 보는 라이선스가 있으면 빌드가 실패한다. 조건을 확인하고 그 파일의 `KNOWN`·`SAME_AS` 나 `desktop/app/licenses/crates/<크레이트>.txt` 에 더한다.
- Tauri CLI 버전은 `desk-package.yml` 에 고정한다. 올리면 제거할 때 데이터를 지우는 `desktop/app/windows/hooks.nsh` 의 변수 이름이 템플릿에 그대로 있는지 본다.

절차:

1. `feature/*` 에서 `desktop/Cargo.toml` 의 `version` 을 올리고 `cargo check --manifest-path desktop/Cargo.toml` 로 잠금 파일을 맞춘다.
2. Actions 의 CI 를 그 브랜치로 수동 실행하면서 **Desk 설치 파일도 만들어 시험한다**를 켜고 `desk-package` 가 통과하는지 본다.
3. `dev` 를 `main` 에 머지하고 배포가 끝나면 `main` 커밋에 태그를 민다.

   ```bash
   git fetch origin
   tag="desk-v$(git show origin/main:desktop/Cargo.toml | sed -n 's/^version = "\(.*\)"/\1/p')"
   git tag "$tag" origin/main && git push origin "$tag"
   ```

4. 릴리즈에 설치 파일, `SHA256SUMS.txt`, TinyMCE 소스가 있는지 보고, 윈도우 11 PC 에서 내려받아 설치해 본다.
