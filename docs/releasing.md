# 릴리즈

## 버전 규칙

- 태그는 `vMAJOR.MINOR.PATCH` 이고 `Cargo.toml` 의 `version` 과 같다. `main` 의 커밋에만 붙인다.
- 1.0 전까지는 다음을 따른다.
  - **minor**: 기능 추가, 최소 Rust 버전 인상, 운영자가 조치해야 하는 변경, 비호환 마이그레이션.
  - **patch**: 조치 없이 올릴 수 있는 수정.
- `main` 머지는 곧 운영 배포다. 태그와 릴리즈는 배포가 성공한 뒤 만든다.

## 배포 산출물

**소스로만 배포한다. 미리 빌드한 실행 파일과 체크섬은 제공하지 않는다.** (2026-12-30 결정, #75)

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
   ```

3. 직전 버전으로 만든 DB 에 새 실행 파일을 올려 마이그레이션, `/readyz`, 로그인 화면을 확인한다.
4. `dev` 를 `main` 에 머지하고(merge commit) Deploy 워크플로가 성공했는지 본다.
5. 아래 틀로 릴리즈 노트를 쓰고 `main` 커밋에 태그와 릴리즈를 만든다.

## 릴리즈 노트 틀

해당 사항이 없어도 항목을 지우지 말고 "없음" 이라고 적는다.

```markdown
(한두 문장 요약. 조치가 필요한 변경이 있으면 여기서 먼저 알린다)

## ⚠️ 조치가 필요한 변경

## 변경 사항

## 마이그레이션

(개수, 파일 이름, 호환 여부)

## 업그레이드

(upgrade.md 의 해당 구간 링크)

## 알려진 제한
```
