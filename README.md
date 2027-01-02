# AINoto

> **AILeno의 가벼움 위에 세운 초고속 Rust 기반 게시판 엔진, AINoto**
>
> Write fast, serve lighter — A modern board engine built on AILeno.

**[🚀 데모 보기](https://noto.aivance.kr)** · **[⏱️ 5분 빠른 시작](#빠른-시작)** · **[💬 Discussions](https://github.com/aivance-kr/AINoto/discussions)** · **[🐛 이슈 등록](https://github.com/aivance-kr/AINoto/issues)** · **[📦 릴리스](https://github.com/aivance-kr/AINoto/releases)**

[AILeno](https://github.com/aivance-kr/AILeno) 프레임워크(git 태그 `v0.6.0`) 위에서 만든 서버 렌더링(SSR) 커뮤니티 게시판입니다.
뷰·CSS·마이그레이션을 실행 파일에 담아 바이너리 하나로 배포합니다.

## 주요 기능

- **게시판**: 다중 게시판, 게시판별 읽기·쓰기·댓글 권한, 목록 스킨 4종(`list`·`blog`·`gallery`·`faq`), 태그, 시리즈, 공지, 비밀글, 예약 발행, 수정 이력, 검색
- **회원**: 이메일 인증 가입, 비밀번호 재설정, 소셜 로그인(Google·네이버·카카오), 탈퇴
- **운영자**(`/admin`): 게시판·회원·게시물·미디어·메뉴·페이지·배너 관리, 방문 통계, 활동 로그, 휴지통, 2단계 인증(TOTP), 백업
- **스팸·보안**: 댓글 승인, 금칙어, IP 차단, 속도 제한, CSRF 방어, HTML 정화
- **확장**: 테마(내장 + 업로드), 플러그인, 웹훅, 뉴스레터, 글쓰기 AI 보조(Groq, 선택)
- **SEO·다국어**: 사이트맵, RSS, `llms.txt`, OG 이미지 생성, IndexNow, 리다이렉트, 한국어·영어

## 성능

글 5만 건이 든 게시판에서 측정하며 병목을 줄였습니다. 로컬 MySQL, release 빌드 기준입니다.

| 화면 | 개선 전 | 개선 후 | 적용한 방법 |
|------|--------:|--------:|-------------|
| 목록 1페이지 | 131ms | 11ms | 지연 조인 + 커버링 인덱스 ([#274](https://github.com/aivance-kr/AILeno/issues/274)) |
| 목록 500페이지 | 143ms | 11ms | 〃 |
| 목록 2500페이지 | 147ms | 17ms | 〃 |
| 제목 검색 | 51ms | 41ms | COUNT 생략·`lower()` 제거 ([#278](https://github.com/aivance-kr/AILeno/issues/278)) + 전문 인덱스 ([#279](https://github.com/aivance-kr/AILeno/issues/279)) |
| 전체 검색 | 261ms | 44ms | 〃 |
| 전체 검색 (결과 0건) | 592ms | 2ms | 〃 |
| 홈, 동시 접속 50 (p95) | 4.8s | 25ms | 글 수·최신글 60초 캐시 ([#283](https://github.com/aivance-kr/AILeno/issues/283)) |

목록·검색은 요청을 하나씩 보낸 응답 시간의 중앙값이고, 홈은 ApacheBench 부하 측정값(개선 후 2,911 req/s)입니다.

- **목록**: 한 페이지 분량의 글 id 만 인덱스로 먼저 고른 뒤 작성자·썸네일을 붙입니다. 필터 컬럼을 모두 담은 `idx_posts_list` 로 건수도 인덱스만 읽어 셉니다.
- **검색**: 전문 인덱스로 후보를 좁히고 `LIKE` 로 다시 확인해 결과는 이전과 같습니다. 목록이 한 페이지를 못 채우면 건수 쿼리를 생략합니다.
- **홈**: 열람자 권한별로 캐시하고, 글을 쓰거나 고치거나 지우면 바로 무효화합니다.

운영 서버에서 네트워크를 포함해 잰 값도 전체 검색 597 → 154ms, 결과 0건 검색 1,287 → 77ms 로 줄었습니다([#277](https://github.com/aivance-kr/AILeno/issues/277)).

> 검색 효과는 DB 에 따라 다릅니다. MariaDB 는 ngram 파서가 없어 `LIKE` 로 동작하고, PostgreSQL 은 세 글자 이상 검색어부터 인덱스를 탑니다.

측정 방법은 [대용량 성능 측정](docs/book/src/deploy/deployment-ainoto.md#대용량-성능-측정-더미-글-5만-건)에 있습니다. 읽기 경로 부하는 서버를 띄운 뒤 `scripts/bench-ainoto.sh` 로 잽니다(`ab` 필요).

## 요구 사항

| 항목 | 버전 |
|------|------|
| Rust | 1.94 이상 (`wasm` feature 는 1.97 이상) |
| DB | SQLite(DB 서버 불필요), 또는 MySQL 8.0 / MariaDB 10.6 이상, PostgreSQL(CI 기준 16) |

## 빠른 시작

### Docker 로 설치 (DB 서버 없이)

서버에 설치해 운영하려면 HTTPS·메일·첫 로그인까지 순서대로 적은 **[설치 문서](docs/install.md)** 를 따릅니다. 아래는 요약입니다.

Docker 와 Docker Compose 만 있으면 됩니다. DB 는 SQLite 파일 하나를 씁니다. 첫 빌드는 소스를 컴파일하므로 몇 분 걸립니다.

1. 소스를 받아 띄웁니다.

   ```bash
   git clone https://github.com/aivance-kr/AINoto.git
   ```

   ```bash
   cd AINoto
   ```

   ```bash
   docker compose up -d --build
   ```

2. 설치 코드를 확인합니다.

   ```bash
   docker compose logs ainoto
   ```

3. <http://127.0.0.1:3000> 을 열어 설치 코드·서비스 주소·운영자 계정·메일을 입력합니다. 설치가 끝나면 서버가 자동으로 시작되고, `/admin/login` 에서 로그인합니다.

내 컴퓨터에서 써 보기만 할 때는 서비스 주소를 `http://127.0.0.1:3000`, 실행 환경을 **개발**, 메일 발송 방식을 **설정 안 함** 으로 고르고 리버스 프록시 체크를 풉니다. 운영 환경은 메일 설정이 필수입니다.

- **접속 범위**: 기본은 그 서버 안에서만 열립니다. 원격 서버라면 내 컴퓨터에서 SSH 터널(`ssh -L 3000:127.0.0.1:3000 <서버>`)을 연 뒤 설치하고, 운영할 때는 HTTPS 리버스 프록시를 앞에 둡니다. 포트를 바꾸려면 `AINOTO_PORT=8080 docker compose up -d` 처럼 실행합니다.
- **데이터**: `.env`, DB, 업로드 파일은 모두 `ainoto-data` 볼륨(`/data`)에 있습니다. `docker compose down` 으로는 지워지지 않지만 `docker compose down -v` 는 모두 지웁니다.
- **설정 변경**: 아래 명령으로 `.env` 를 꺼내 고친 뒤 다시 넣고 재시작합니다.

  ```bash
  docker compose cp ainoto:/data/.env ./ainoto.env
  ```

  ```bash
  vi ainoto.env
  ```

  ```bash
  docker compose exec -T ainoto sh -c 'cat > /data/.env' < ainoto.env && rm ainoto.env
  ```

  ```bash
  docker compose restart
  ```

- **업데이트**: `git pull` 뒤 `docker compose up -d --build` 를 다시 실행합니다. DB 마이그레이션은 시작할 때 적용됩니다. 되돌릴 수 있게 올리는 방법은 [업그레이드·롤백](docs/upgrade.md) 에 있습니다.

### 소스로 실행 (SQLite)

DB 서버 없이 파일 하나로 띄웁니다. MySQL·PostgreSQL 을 쓰려면 아래 [MySQL / MariaDB](#mysql--mariadb-로-실행), [PostgreSQL](#postgresql-로-실행) 절을 봅니다.

1. 소스를 받습니다.

   ```bash
   git clone https://github.com/aivance-kr/AINoto.git
   ```

   ```bash
   cd AINoto
   ```

2. 설정 파일을 복사합니다.

   ```bash
   cp .env.example .env
   ```

3. `.env` 를 열어(`vi .env`) `DATABASE_URL` 을 아래처럼 바꾸고, 첫 운영자 계정으로 쓸 `ADMIN_SEED_EMAIL`·`ADMIN_SEED_PASSWORD`(8~72자)를 채웁니다. DB 파일은 다음 단계에서 만들어지며, 상대 경로는 명령을 실행하는 위치가 기준입니다.

   ```
   DATABASE_URL=sqlite://storage/ainoto.db?mode=rwc
   ```

4. 마이그레이션을 적용하고 운영자를 만든 뒤 서버를 띄웁니다.

   ```bash
   cargo spark-sqlite migrate
   ```

   ```bash
   cargo spark-sqlite db:seed AdminSeeder
   ```

   ```bash
   cargo spark-sqlite serve
   ```

사이트는 <http://127.0.0.1:3000>, 운영자 화면은 <http://127.0.0.1:3000/admin> 입니다.

처음에는 게시판이 없어 첫 화면이 비어 있습니다.

1. `/admin` 에 로그인해 **게시판 → 게시판 만들기** 로 게시판을 추가합니다.
2. 글을 쓰려면 [`/login`](http://127.0.0.1:3000/login) 에서 같은 계정으로 한 번 더 로그인합니다. 운영자 화면과 사이트의 로그인은 따로 관리됩니다.

메일 설정이 비어 있으면 개발 환경에서는 인증·재설정 메일을 로그로만 출력합니다.

> **`CSRF 세션 토큰이 없거나 만료되었습니다` (403) 가 나올 때**: 같은 브라우저에서 다른 AILeno 앱을 `127.0.0.1` 의 다른 포트로 함께 열었는지 확인합니다. 세션 쿠키 이름이 같고 쿠키는 포트를 구분하지 않아 로그인이 서로 풀립니다. 한쪽은 `127.0.0.1`, 다른 쪽은 `localhost` 로 접속하면 됩니다.

SQLite 를 쓸 때 알아 둘 점:

- 쓰기는 한 번에 하나씩 처리됩니다. 서버 한 대로 운영하는 소규모 사이트에 맞습니다.
- 게시판 검색은 인덱스 없이 `LIKE` 로 동작합니다.
- 실행 중에는 `ainoto.db` 옆에 `-wal`·`-shm` 파일이 함께 생깁니다. `ainoto.db` 만 복사하면 최근 글이 빠질 수 있으니 백업은 운영자 화면의 백업 기능을 씁니다.

### MySQL / MariaDB 로 실행

DB 를 먼저 만듭니다.

```bash
mysql -u root -p -e "CREATE DATABASE ainoto CHARACTER SET utf8mb4"
```

위 "소스로 실행" 의 3번에서 `DATABASE_URL` 을 `mysql://` 주소로 두고 DB 계정에 맞춥니다. 명령은 `cargo spark-sqlite` 대신 `cargo spark` 를 씁니다.

```bash
cargo spark migrate
```

```bash
cargo spark db:seed AdminSeeder
```

```bash
cargo spark serve
```

> DB 비밀번호에 `@`, `#`, `/` 같은 특수문자가 있으면 URL 인코딩해서 적습니다(`@` → `%40`, `#` → `%23`, `/` → `%2F`). 그대로 적으면 `failed to lookup address information` 같은 연결 오류가 날 수 있습니다.

### PostgreSQL 로 실행

`DATABASE_URL` 을 `postgres://` 주소로 바꾸고, 모든 명령에 feature 를 지정합니다. 주소 스킴과 빌드가 일치해야 합니다.

```bash
cargo run --no-default-features --features postgres -- migrate
```

```bash
cargo run --no-default-features --features postgres -- serve
```

## 설정

전체 항목과 설명은 [`.env.example`](.env.example) 에 있습니다. 주로 바꾸는 값은 다음과 같습니다.

| 변수 | 용도 |
|------|------|
| `DATABASE_URL` | DB 접속 주소 |
| `AUTO_MIGRATE` | 기동 시 마이그레이션 자동 적용 (미설정 시 운영에서만 켜짐) |
| `APP_BASE_URL` | 메일 링크·소셜 로그인 콜백에 쓰는 서비스 주소 |
| `JWT_SECRET`, `VIEW_HASH_SALT`, `TOTP_ENCRYPTION_KEY` | 비밀 값. 운영에서는 반드시 새로 생성 |
| `BREVO_API_KEY` 또는 `SMTP_HOST` | 메일 발송. 운영에서는 둘 중 하나와 발신 주소가 필수 |
| `SOCIAL_*` | 소셜 로그인. ID·시크릿을 모두 채운 제공자만 노출 |
| `GROQ_API_KEY` | 글쓰기 AI 보조. 비우면 기능을 숨김 |
| `AIVOCA_SITE_SECRET` | AIVoca 채팅 위젯 비밀키. 비우면 위젯을 켤 수 없음 |

### 빌드 feature

| feature | 설명 |
|---------|------|
| `mysql` (feature 를 지정하지 않을 때) | MySQL / MariaDB |
| `postgres` | PostgreSQL. `--no-default-features` 와 함께 사용 |
| `sqlite` | SQLite. `--no-default-features` 와 함께 사용 |
| `wasm` | 업로드한 Wasm 플러그인 실행. 끄면 내장 플러그인만 동작 |

## 개발

```bash
cargo spark routes               # 라우트·필터 목록
cargo spark make:migration add_x # 마이그레이션 SQL 쌍 생성 (make:controller, make:model 등도 지원)
cargo spark migrate:rollback     # 마지막 마이그레이션 1단계 되돌리기
```

이미 배포된 마이그레이션 파일은 수정하지 않습니다(체크섬이 달라져 기동에 실패). 항상 새 파일을 추가하고, `migrations/`, `migrations-postgres/`, `migrations-sqlite/` 를 함께 맞춥니다.

### 테스트

DB 테스트에는 `TEST_DATABASE_URL` 이 필요하며 DB 이름은 `_test` 로 끝나야 합니다. 없으면 DB 테스트를 건너뜁니다(CI 에서는 실패). SQLite 는 테스트마다 임시 파일을 쓰므로 접속 정보 없이 `cargo test --no-default-features --features sqlite` 로 전부 돌아갑니다.

```bash
cargo test
```

### Git 훅

클론마다 한 번 활성화합니다. 푸시 전에 포맷·clippy·MySQL/PostgreSQL 테스트를 실행합니다.

```bash
git config core.hooksPath .githooks
```

```bash
cp .githooks/test-db.env.example .githooks/test-db.env
```

복사한 `.githooks/test-db.env` 에 두 테스트 DB 의 접속 정보를 채웁니다. 문서만 바꾼 푸시는 검증을 생략합니다(테스트가 읽는 `docs/theme-contract.md`·`docs/plugin-contract.md` 는 제외).

### 브랜치

`feature/*` →(squash)→ `dev` →(merge commit)→ `main`. `main` 에 푸시되면 운영 서버로 배포됩니다.

## 디렉터리 구조

| 경로 | 내용 |
|------|------|
| `src/main.rs` | 라우트·필터·크론 등록 |
| `src/app/` | 컨트롤러, 서비스, 모델, 필터, 잡, 시더, 테스트 |
| `src/bin/` | `ainoto-install`(웹 인스톨러), `ainoto-restore`(백업 복원) |
| `views/`, `public/` | MiniJinja 템플릿, 정적 파일 |
| `migrations/`, `migrations-postgres/` | DB 별 마이그레이션 |
| `locales/` | 번역(`ko`, `en`) |
| `deploy/` | 운영 배포 스크립트, systemd 유닛, Apache vhost |
| `scripts/` | 성능 측정 스크립트 |

## 문서

- [로드맵](docs/ROADMAP.md) · [제품 요구사항(PRD)](docs/PRD.md) · [기술 설계(TRD)](docs/TRD.md) · [AICreo 기능 이식 로드맵](docs/aicreo-feature-roadmap.md)
- [설치](docs/install.md) · [배포와 웹 인스톨러](docs/book/src/deploy/deployment-ainoto.md) · [업그레이드·롤백](docs/upgrade.md) · [백업·복원](docs/backup.md) · [릴리즈](docs/releasing.md)
- [테마 만들기](docs/theme-contract.md) · [플러그인·웹훅 연동](docs/plugin-contract.md)
- [배포 QA](docs/qa.md) · [접근성 점검](docs/accessibility.md)

## 저장소 이력

이 저장소의 이력은 `aivance-kr/AILeno` 의 `apps/ainoto` 에서 추출했습니다.
커밋 메시지·코드 주석의 이슈/PR 번호(`#NNN`)는 **AILeno 저장소 기준**입니다.

## 라이선스

AINoto 자체 코드는 [Apache License 2.0](LICENSE) 을 따릅니다. 함께 담긴 아래 구성 요소는 각자의 라이선스를 따릅니다.

| 구성 요소 | 라이선스 |
|-----------|----------|
| [TinyMCE](public/vendor/tinymce/license.md) (글쓰기 에디터) | GPL-2.0 이상 또는 Tiny 상용 라이선스. 이 저장소는 GPL 로 사용 |
| 글꼴 [Pretendard](public/vendor/fonts/LICENSE-Pretendard.txt) · [Noto Serif KR](public/vendor/fonts/LICENSE-NotoSerifKR.txt) · [IBM Plex Mono](public/vendor/fonts/LICENSE-IBMPlexMono.txt) | SIL Open Font License 1.1 |

> TinyMCE 는 빌드할 때 실행 파일에 포함됩니다. 빌드한 바이너리를 배포하려면 GPL 조건도 확인하세요. [AINoto Desk](docs/desk.md) 설치 파일은 TinyMCE 소스를 같은 릴리즈에 함께 올립니다.
