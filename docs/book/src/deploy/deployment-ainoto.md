# AINoto 배포 (noto.aivance.kr)

AINoto 저장소(`aivance-kr/AINoto`)가 직접 운영 서버의 `~/AINoto` 로 배포합니다. AILeno 와는 서버만 공유하고 서비스·포트·`.env` 가 따로입니다. `main` push 시 `Deploy` 워크플로(`.github/workflows/deploy.yml`)가 빌드 → scp(`~/AINoto/incoming`) → `deploy/deploy-ainoto.sh` 순으로 실행합니다.

| 항목 | AILeno | AINoto |
|------|--------|--------|
| 도메인 | leno.aivance.kr | noto.aivance.kr |
| 포트 | 13040 | 13041 |
| 서비스 | `aileno` | `ainoto` |
| 체크아웃 | `~/AILeno` | `~/AINoto` |
| 바이너리 | `~/AILeno/bin/aileno` | `~/AINoto/bin/ainoto` |
| `.env` | `~/AILeno/.env` | `~/AINoto/.env` |
| 배포 스크립트 | `deploy/deploy.sh` | `deploy/deploy-ainoto.sh` |

필요한 설정: secrets `DEPLOY_HOST`/`DEPLOY_USER`/`DEPLOY_SSH_KEY`/`DEPLOY_PORT`/`DEPLOY_PATH`(서버 체크아웃 경로), 변수 `AINOTO_DB`(선택), environment `production`.

> ⚠️ **마이그레이션 포함 배포**: 앱이 기동할 때 `AUTO_MIGRATE=true` 면 마이그레이션이 적용됩니다. 기존 마이그레이션 파일 내용을 바꾸면 `_sqlx_migrations` 체크섬이 달라져 기동에 실패하므로 절대 수정하지 말고 새 파일만 추가하세요. 저장소 이전 전후로 파일 내용은 바이트 단위로 같아야 합니다.

## 웹 인스톨러 (`ainoto-install`)

위 서버 절차와 별개로, 빌드한 실행 파일만 받아 설치할 때 씁니다. `.env` 가 없을 때만 동작합니다.

```bash
cargo build --release --bin ainoto --bin ainoto-install
```

PostgreSQL 은 `--no-default-features --features postgres` 를 덧붙입니다. 빈 DB 를 먼저 만들고, `.env` 를 둘 디렉터리(`ainoto` 를 실행할 작업 디렉터리)에서 실행합니다. 아래는 저장소의 저장소 루트 에서 실행하는 예입니다.

```bash
../../target/release/ainoto-install
```

1. 콘솔에 `http://127.0.0.1:3000` 과 1회용 **설치 코드**가 출력됩니다. 다른 컴퓨터에서 접속하려면 `--host 0.0.0.0 --port 3000` 을 주거나, 리버스 프록시·SSH 터널을 거칩니다(HTTPS 가 아니면 입력값이 평문으로 전송되므로 SSH 터널을 권장합니다).
2. 첫 화면의 안내를 확인하고 설치 코드·사이트·DB·운영자 계정·메일 값을 입력합니다.
3. 마이그레이션 → 운영자 생성 → `.env` 작성(권한 600) 후 인스톨러가 종료합니다.
4. `../../target/release/ainoto serve` 로 시작합니다.

`.env` 가 있으면 인스톨러는 실행을 거부합니다. 값은 `.env`(접속·메일 등)와 운영자 사이트 설정(사이트명·로고·업로드 한도 등)에서 바꿉니다. `.env` 를 잃고 기존 DB 로 다시 설치하면 새 암호화 키가 만들어져 기존 2단계 인증은 다시 등록해야 합니다.

## 서버 최초 1회 준비

1. 저장소를 `~/AINoto`에 클론하고, 사용할 DB(MySQL/MariaDB, 또는 PostgreSQL. AINoto 전용)를 만듭니다. PostgreSQL 을 쓰려면 저장소 변수 `AINOTO_DB=postgres` 를 두어 Deploy 가 `--no-default-features --features postgres` 로 빌드하게 하고, `DATABASE_URL` 은 `postgres://` 로 씁니다. 레거시 `/api/v1`(CI4 `tb_*` 호환 API)은 MySQL 빌드에서만 켜집니다.
2. Actions 에서 Deploy 워크플로를 한 번 실행합니다. 서비스 등록 전이라 AINoto 재시작 단계에서 실패해도 정상이고, 바이너리는 `bin/ainoto` 에 놓입니다.
3. 서버에서 설치 스크립트를 실행합니다(배포 계정).

```bash
bash ~/AINoto/deploy/setup-ainoto.sh
```

스크립트가 하는 일: `.env` 생성(운영 값·`JWT_SECRET` 자동 채움) → 필수 값 확인(`AUTO_MIGRATE=true` 보정) → 서비스 등록·배포(마이그레이션 적용) → 첫 운영자 시드(`ADMIN_SEED_EMAIL`/`ADMIN_SEED_PASSWORD`, 성공하면 비밀번호 삭제) → Apache vhost 복사·반영(root 소유 파일, 기존 심볼릭 링크는 교체).

- 처음에는 `DATABASE_URL`, 메일 설정(`BREVO_API_KEY` 또는 `SMTP_HOST`, 발신 `MAIL_FROM`/`SMTP_FROM`), `ADMIN_SEED_EMAIL`, `ADMIN_SEED_PASSWORD` 가 비어 있어 안내를 출력하고 멈춥니다(종료 코드 2). `.env` 에 채우고 **같은 명령을 다시 실행**하면 이어서 진행합니다. 여러 번 실행해도 안전합니다.
- 비밀번호 없는 sudo 가 없으면 vhost 단계에서 실행할 명령 두 줄을 출력합니다. 관리자가 그대로 실행하면 됩니다. `loginctl enable-linger` 도 같은 방식입니다.
- 도메인·포트를 바꾸려면 `NOTO_DOMAIN`, `NOTO_PORT` 환경변수로 넘깁니다(기본 `noto.aivance.kr`, `13041`).

로그: `journalctl --user -u ainoto`. 확인: `curl -fsS https://noto.aivance.kr/readyz`

## 수동 절차 (스크립트가 하는 일)

`.env` 필수 값: `APP_ENV=production`, `APP_PORT=13041`, `DATABASE_URL`, `JWT_SECRET`(32바이트 이상), `APP_BASE_URL=https://noto.aivance.kr`, `SESSION_SECURE=true`, `TRUST_PROXY=true`, `FORCE_HTTPS=true`, `FORCE_HTTPS_HOSTS=noto.aivance.kr`, `BREVO_API_KEY`(또는 `SMTP_HOST`), `MAIL_FROM`(또는 `SMTP_FROM`).

```bash
systemctl --user link ~/AINoto/deploy/ainoto.service
```

```bash
systemctl --user enable ainoto
```

```bash
bash ~/AINoto/deploy/deploy-ainoto.sh
```

vhost 원본은 `deploy/ainoto.apache.conf` 입니다. Apache 가 `/etc/apache2` 만 읽으므로 이 단계만 저장소 밖 경로를 씁니다(root 필요). `*.aivance.kr` 인증서와 DNS 는 leno 와 공용입니다.

심볼릭 링크로 걸지 않고 **root 소유 파일로 복사**합니다. 링크로 두면 배포 계정이 저장소 파일을 고쳐 root 가 읽는 Apache 설정을 바꿀 수 있습니다. 아래 명령은 배포 계정의 셸에서 실행합니다(`~` 가 배포 계정의 홈이어야 합니다).

```bash
sudo install -m 644 -o root -g root ~/AINoto/deploy/ainoto.apache.conf /etc/apache2/sites-available/noto.aivance.kr.conf
```

```bash
sudo a2ensite noto.aivance.kr && sudo apache2ctl configtest && sudo systemctl reload apache2
```

### vhost 를 고쳤을 때

복사본이라 `deploy/ainoto.apache.conf` 변경은 배포만으로 반영되지 않습니다. 먼저 차이를 확인합니다(출력이 없으면 이미 같습니다).

```bash
diff /etc/apache2/sites-available/noto.aivance.kr.conf ~/AINoto/deploy/ainoto.apache.conf
```

내용이 맞으면 위의 `sudo install` → `sudo a2ensite … configtest … reload` 두 명령을 다시 실행합니다. `configtest` 가 실패하면 reload 는 실행되지 않고 기존 설정으로 계속 동작합니다.

### 기존 서버의 심볼릭 링크를 복사본으로 교체

이전 버전 스크립트로 설치한 서버는 vhost 가 링크일 수 있습니다. 출력이 `l` 로 시작하면 링크입니다.

```bash
ls -l /etc/apache2/sites-available/noto.aivance.kr.conf
```

링크면 위의 두 명령을 그대로 실행합니다. `install` 이 링크를 지우고 그 자리에 복사본을 만들며, 저장소 원본은 바뀌지 않습니다. 비밀번호 없는 sudo 가 있으면 `setup-ainoto.sh` 를 다시 실행해도 교체됩니다. 교체 후 아래 출력이 `regular file root:root 644` 인지 확인합니다.

```bash
stat -c '%F %U:%G %a' /etc/apache2/sites-available/noto.aivance.kr.conf
```

## 실시간 채팅 운영

채팅은 기본으로 꺼져 있습니다. `/admin/chat` 에서 켜고 끄며, 방 관리·회원 차단·메시지 보존 기간도 같은 화면에서 다룹니다. 차단은 채팅이 꺼져 있어도 할 수 있습니다.

- **서버는 한 대만 띄웁니다.** 접속자 목록·입장권·메시지 전달을 프로세스 메모리에서 처리합니다. 두 대 이상 띄우면 서로 다른 서버에 붙은 회원끼리 메시지가 보이지 않고, 입장권을 받은 서버와 접속한 서버가 다르면 입장에 실패합니다.
- **메시지 보존 기간**은 기본 90일입니다(0은 무기한). 매일 05:30 에 지난 메시지를 완전히 지웁니다. 채팅이 꺼져 있어도 지우고, 여러 번 실행해도 결과가 같습니다.
- **운영자가 다른 회원의 메시지를 지우면** `/admin` 활동 로그에 `DELETE /chat/<방>/messages/<번호>` 로 남습니다. 본문은 남지 않습니다.

### Apache 대기 시간

서버가 30초마다 ping 을 보내 조용한 방의 연결도 계속 살아 있습니다. Apache 2.4.67 을 거쳐 아무 메시지 없이 10분 30초 동안 재 보니 `ProxyTimeout` 이 없을 때, 40초일 때, 20초일 때 모두 끊긴 연결이 없었습니다. 즉 `ProxyTimeout` 은 이미 열린 웹소켓을 끊지 않았습니다.

운영 서버는 Apache 2.4.58 이라 같은 결과인지 확인한 것은 아닙니다. `Timeout`(운영 300초)이나 `ProxyTimeout` 을 줄일 일이 있으면 ping 간격보다 넉넉한 60초 이상으로 둡니다.

### 배포 뒤 재접속과 속도 제한

서버를 다시 시작하면 접속하던 화면이 스스로 다시 붙습니다. 재접속 한 번에 요청 2개(입장권, 웹소켓)를 쓰고, 속도 제한 기본값은 IP 당 60초에 120개입니다. 같은 IP(회사·학교 공유기)에서 대략 60명 넘게 쓰면 일부는 제한에 걸려 늦게 붙습니다.

| 같은 IP 인원 | 제한에 걸린 사람 | 절반이 붙기까지 | 모두 붙기까지 |
|---:|---:|---:|---:|
| 50 | 0 | 8초 | 10초 |
| 100 | 59 | 71초 | 90초 |
| 200 | 141 | 74초 | 207초 |
| 200 (`RATE_LIMIT_MAX=800`) | 0 | 4초 | 5초 |

이런 이용이 예상되면 `.env` 의 `RATE_LIMIT_MAX` 를 `같은 IP 인원 × 4` 이상으로 올리고 재시작합니다(예: 200명이면 `RATE_LIMIT_MAX=800`). 모든 경로에 적용되는 값이라 필요한 만큼만 올립니다.

부하는 `scripts/chat-load.mjs` 로 잽니다. 준비와 사용법은 파일 첫머리에 있습니다.

## 대용량 성능 측정 (더미 글 5만 건)

운영 DB 에 더미 글을 넣어 목록·깊은 페이지·검색 응답을 재고, 더미만 지웁니다. 더미는 전용 게시판 `perf-test` 에만 들어가고(글쓴이는 첫 운영자), 정리 때 이 게시판과 그 글만 지우므로 기존 게시판·글은 그대로입니다. 측정하는 동안 `/b/perf-test` 가 공개되므로 끝나면 바로 정리합니다. 배포 계정으로 위에서부터 실행합니다.

1. 넣기(약 10초). 건수는 `PERF_SEED_COUNT`(기본 50000). 여러 번 실행해도 부족분만 채웁니다.

```bash
cd ~/AINoto && PERF_SEED_ALLOW_PRODUCTION=true ~/AINoto/bin/ainoto db:seed PerfSeeder
```

2. 측정. 경로마다 세 번 워밍업한 뒤 10번 재서 중앙값(ms)을 출력합니다. `알파` 는 글 10건 중 1건의 제목에, `zzznone` 은 어디에도 없는 단어라 전 행 검색 비용을 봅니다.

```bash
for p in "" "?page=500" "?page=2500" "?q=%EC%95%8C%ED%8C%8C&field=title" "?q=%EC%95%8C%ED%8C%8C" "?q=zzznone"; do u="https://noto.aivance.kr/b/perf-test$p"; for i in 1 2 3; do curl -s -o /dev/null "$u"; done; m=$(for i in $(seq 10); do curl -s -o /dev/null -w '%{time_starttransfer}\n' "$u"; done | sort -n | sed -n 5p); echo "$(awk "BEGIN{printf \"%.0f\", $m*1000}")ms  /b/perf-test$p"; done
```

3. 정리. `perf-test` 게시판이 `PerfSeeder` 가 만든 것일 때만 지웁니다(1,000건씩 나눠 삭제).

```bash
cd ~/AINoto && PERF_SEED_ALLOW_PRODUCTION=true ~/AINoto/bin/ainoto db:seed PerfCleanup
```

참고 수치(로컬 MySQL, 5만 건, 앱 직접 호출): 1페이지 11ms, 500페이지 11ms, 2500페이지 17ms. 검색은 전문 인덱스(아래) 적용 후 제목 `알파` 41ms, 전체 `알파` 44ms, `zzznone` 2ms(적용 전 49·178·206ms).

## 게시판 검색 전문 인덱스 (이슈 #279)

제목·본문 검색은 `LIKE '%…%'` 대신 DB 전문 인덱스로 후보를 좁힙니다. 결과는 LIKE 와 같습니다(인덱스로 고른 후보를 LIKE 로 다시 확인).

- **MySQL 8**: `posts (title, content)` FULLTEXT `WITH PARSER ngram` 인덱스 `ft_posts_search` 하나. 마이그레이션이 불용어를 끄고 만듭니다(켜 두면 ngram 이 `a`·`i` 가 든 토큰을 버려 `data` 같은 영어 단어가 안 찾아짐). 글자·숫자로만 된 `ngram_token_size`(기본 2) 글자 이상 단어만 인덱스로 찾고, 한 글자·기호가 든 검색어(`C++`)만 있으면 LIKE 로 검색합니다.
- **MariaDB**: ngram 파서가 없어 마이그레이션이 인덱스를 건너뛰고, 검색은 LIKE 로 동작합니다.
- **PostgreSQL**: `pg_trgm` 확장 + `title`·`content` GIN trigram 인덱스. ILIKE 가 그대로 씁니다. 3글자 이상 단어가 있어야 인덱스를 타므로 2글자 검색(`알파`)은 여전히 전체 스캔입니다. DB 의 `LC_CTYPE` 가 `C` 면 한글이 trigram 에서 빠지니 `SELECT show_trgm('알파');` 가 빈 배열이 아닌지 확인합니다. PostgreSQL 13+ 에서 `pg_trgm` 은 신뢰 확장이라 DB 에 `CREATE` 권한이 있는 소유자면 만들 수 있고, 아니면 슈퍼유저가 먼저 `CREATE EXTENSION pg_trgm;` 을 실행합니다.
- 본문은 정화된 HTML 이라 태그·속성 문자열(`class`, `href` 등)도 색인되고 검색됩니다. LIKE 때와 같은 동작입니다.
- 태그 검색은 인덱스 없이 LIKE(태그 표는 작음). 전체 필드 검색은 제목·본문 조건과 태그 조건을 UNION 으로 나눠 각각 인덱스를 탑니다.

**운영 적용**: 배포 시 `AUTO_MIGRATE` 로 적용됩니다. MySQL 은 첫 FULLTEXT 인덱스를 만들 때 테이블을 다시 만들고 그동안 글쓰기·수정이 막힙니다(로컬 5만 건 약 10초). 글이 많으면 한산한 시간에 배포합니다. 중간에 끊겨 마이그레이션 기록만 실패로 남으면(`_sqlx_migrations.success = 0`) 그 행을 지우고 다시 배포합니다. 인덱스가 이미 있으면 건너뜁니다.

```bash
mysql -e "DELETE FROM _sqlx_migrations WHERE version = 20261217215908 AND success = 0" <DB 이름>
```
