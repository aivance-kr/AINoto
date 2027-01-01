# 백업 · 복원 (이슈 #150)

## 무엇이 들어가나

`/admin/backups` 에서 만든 ZIP 하나에 아래가 들어간다.

| 경로 | 내용 |
|------|------|
| `manifest.json` | 형식 버전, DB 종류, 마이그레이션 버전, 표별 컬럼·행 수 |
| `db/<표>.jsonl` | 표 데이터(행마다 한 줄, 모든 값을 문자열/null 로 저장). 스키마는 마이그레이션이 만든다 |
| `files/…` | `storage/images`, `storage/attachments`, `storage/plugins`, `storage/themes`, `public/uploads` |

넣지 않는 것: `.env`(비밀키), `views/`·`public/css|js`(소스/바이너리), `sessions`·`queue_jobs`·`cron_locks`(일시 상태), `backups` 표, `storage/backups`.

주의: DB 데이터에는 비밀번호 해시와 웹훅 시크릿(평문 저장)이 들어간다. 백업 파일은 `storage/backups/`(정적 서빙 밖)에 두고 운영자만 내려받게 했으니, 내려받은 파일도 안전한 곳에만 둔다. MySQL 백업은 MySQL 에만, PostgreSQL 백업은 PostgreSQL 에만 복원한다. 바이너리(BLOB/bytea) 컬럼이 생기면 백업이 실패한다(현재 스키마에는 없음).

## 생성·보관

- 화면의 "백업 만들기" → 잡(`BackupCreateJob`)이 만든다. 한 번에 하나만 요청할 수 있고, 생성 중에도 사이트는 멈추지 않는다(읽기 스냅샷 트랜잭션).
- 매일 04:40(서버 시각) 크론(`create_daily_backup`)이 같은 잡으로 백업을 하나 만든다. 기본은 켜짐이고 `.env` 에 `BACKUP_AUTO=false` 를 넣고 서버를 다시 시작하면 꺼진다. 현재 상태는 `/admin/backups` 에 나온다.
  - 이미 만드는 중인 백업이 있으면 그날은 건너뛴다.
  - 그 시각에 서버가 꺼져 있으면(밤에 끄는 PC 등) 그날 백업은 생기지 않고, 켠 뒤에 따라잡지도 않는다. 이때는 화면에서 직접 만든다.
  - 직접 만든 백업도 보관 개수에 함께 센다. 오래 둘 백업은 내려받아 따로 보관한다.
  - 백업은 같은 서버 디스크에 쌓인다. 업로드 파일이 많으면 `BACKUP_KEEP` 을 줄인다. 디스크 장애에 대비하려면 다른 곳에도 복사해 둔다.
- 실패하면 목록에 "실패"와 사유가 남고 다른 잡에는 영향이 없다.
- 새벽 04:50 크론(`purge_backups`)이 최근 `BACKUP_KEEP`개(기본 7)만 남기고 지우며, 1시간 넘게 "대기"·"생성 중"인 행은 실패 처리한다.

## AINoto Desk (윈도우 앱)

Desk 창의 "백업·복원"에서 명령줄 없이 한다. 백업 만들기는 위 운영자 화면을 열고, 최신 백업은 USB·외장 디스크로 복사할 수 있다. `.env` 는 백업에 없으므로 화면에 나온 위치의 파일을 따로 보관한다.

"백업으로 되돌리기"는 파일을 고르고 확인하면 서버를 끄고 아래 `--yes` 와 `--verify` 를 차례로 실행한 뒤 서버를 다시 켠다. 그동안은 서버를 켜거나 끌 수 없다. 실패하면 서버를 꺼 둔 채 실패한 단계와 로그 폴더(`데이터 폴더\logs`)를 보여 준다.

## 복원 (서버 정지 상태)

운영자 화면에는 복원 버튼이 없다. 서버를 멈춘 뒤 `.env` 가 있는 앱 디렉터리에서 실행한다. `.env` 의 `DATABASE_URL` 을 그대로 쓴다. Docker 설치는 [install.md](install.md) 의 명령을 쓴다.

아래는 systemd 로 돌리는 운영 서버(`~/AINoto`)에서 가장 최근 백업으로 되돌리는 명령이다. 다른 백업을 쓰려면 `ZIP` 을 그 파일로 바꾼다.

```bash
cd ~/AINoto
ZIP="$(ls -t storage/backups/*.zip | head -n1)"
systemctl --user stop ainoto
bin/ainoto-restore "$ZIP" --yes && bin/ainoto-restore "$ZIP" --verify
systemctl --user start ainoto
```

| 실행 | 하는 일 |
|------|---------|
| `ainoto-restore <백업.zip>` | 백업 정보만 보여 주고 끝난다(종료 코드 2) |
| `ainoto-restore <백업.zip> --yes` | 실제로 복원한다 |
| `ainoto-restore <백업.zip> --verify` | 바꾸지 않고 현재 DB·파일이 백업과 같은지 대조한다. 다르면 다른 표·파일을 보여 주고 종료 코드 1 |

소스에서 바로 실행할 때는 `ainoto-restore` 대신 `cargo run --release --bin ainoto-restore --` 를 쓴다.

동작 순서: ZIP 확인 → 마이그레이션 적용 → 표·컬럼이 현재 DB 와 맞는지 확인 → 압축 해제(허용 경로만) → DB 교체(**한 트랜잭션**: 자식 표부터 삭제, 부모 표부터 삽입, 행 수 검증, PostgreSQL 은 시퀀스 보정) → 업로드 디렉터리 교체.

- 백업의 마이그레이션 버전이 바이너리보다 새로우면 거부한다. 오래된 백업은 마이그레이션을 적용한 뒤 복원한다(백업에 없는 새 컬럼은 기본값).
- DB 단계에서 실패하면 롤백되어 DB 는 그대로다. 압축 해제 임시 파일은 `storage/restore-<시각>/` 에 남는다.
- 기존 업로드 디렉터리는 지우지 않고 `storage/restore-<시각>/old/` 로 옮긴다. 복원 결과를 확인한 뒤 직접 지운다.
- 파일 교체 단계에서 실패하면 DB 는 이미 복원된 상태다. 메시지가 알려 주는 경로에서 수동으로 옮긴다(`new/` 의 디렉터리를 제자리에, 기존 것은 `old/`).
- 복원 후 서버를 올리면 모든 세션이 비어 있어 다시 로그인해야 한다.

- `--verify` 는 서버를 올리기 전에 실행한다. 서버가 뜨면 방문 기록·로그인 시각이 바뀌어 다르다고 나온다. 대조하는 동안 현재 상태를 `storage/verify-*.zip` 에 떴다가 지우므로 백업 크기만큼 빈 공간이 필요하다.

## 복원 리허설

백업이 실제로 되살아나는지 새 DB·새 폴더에서 확인한다. 운영 DB 와 업로드 파일은 바꾸지 않으므로 서버를 멈추지 않는다. 석 달에 한 번, 그리고 DB 서버를 옮기거나 올리기 전에 한다.

먼저 `/admin/backups` 에서 백업을 새로 만든다. 아래 명령은 가장 최근 백업을 쓴다.

리허설 환경에서 서버는 띄우지 않는다. 복원한 데이터에는 실제 회원 메일 주소와 웹훅이 들어 있어 예약 작업이 밖으로 보낼 수 있다.

### 운영 서버 (MySQL·MariaDB)

빈 DB 를 만들고 앱 계정에 권한을 준다.

```bash
cd ~/AINoto
LIVE_URL="$(sed -n 's/^DATABASE_URL=//p' .env | tail -n1 | tr -d '"')"
DB_USER="$(printf '%s' "$LIVE_URL" | sed -E 's#^[a-z]+://([^:@]+).*#\1#')"
sudo mysql -e "CREATE DATABASE ainoto_rehearsal CHARACTER SET utf8mb4"
sudo mysql -N -e "SELECT CONCAT('GRANT ALL PRIVILEGES ON ainoto_rehearsal.* TO ', QUOTE(user), '@', QUOTE(host), ';') FROM mysql.user WHERE user = '$DB_USER'" | sudo mysql
```

새 폴더에서 복원하고 대조한다. 폴더에 `.env` 가 없어서, `DATABASE_URL` 을 빠뜨리면 운영 DB 로 가지 않고 오류로 끝난다.

```bash
APP=~/AINoto
ZIP="$(ls -t "$APP"/storage/backups/*.zip | head -n1)"
LIVE_URL="$(sed -n 's/^DATABASE_URL=//p' "$APP/.env" | tail -n1 | tr -d '"')"
REHEARSAL_URL="$(printf '%s' "$LIVE_URL" | sed -E 's#/[^/?]+(\?.*)?$#/ainoto_rehearsal\1#')"
mkdir -p ~/ainoto-rehearsal && cd ~/ainoto-rehearsal
DATABASE_URL="$REHEARSAL_URL" "$APP/bin/ainoto-restore" "$ZIP" --yes &&
DATABASE_URL="$REHEARSAL_URL" "$APP/bin/ainoto-restore" "$ZIP" --verify
```

마지막 줄이 `✅ 백업과 일치` 면 성공이다. 위에 나온 표별 행 수(`posts`, `comments`, `users`, `files`)가 실제 사이트 규모와 맞는지 본다. 끝나면 지운다.

```bash
sudo mysql -e "DROP DATABASE ainoto_rehearsal"
rm -rf ~/ainoto-rehearsal
```

### Docker (SQLite)

`compose.yaml` 이 있는 폴더에서 실행한다. 임시 컨테이너 안에서 복원·대조하고 끝나면 컨테이너와 함께 사라진다.

```bash
sudo docker compose run --rm -T ainoto sh -euc '
  mkdir /tmp/rehearsal && cd /tmp/rehearsal
  export DATABASE_URL="sqlite:///tmp/rehearsal/ainoto.db?mode=rwc"
  ZIP="$(ls -t /data/storage/backups/*.zip | head -n1)"
  ainoto-restore "$ZIP" --yes
  ainoto-restore "$ZIP" --verify'
```

### 기록

| 날짜 | 환경 | 데이터 | 결과 |
|------|------|--------|------|
| 2026-12-30 | 개발 장비, MySQL 9.7, 릴리즈 바이너리 | 시드 데이터에 화면으로 쓴 글·댓글·첨부. 회원 7, 글 1001, 댓글 1, 첨부 1 | 일치(표 34개, 1031행). 복원 뒤 댓글 1행과 첨부 1개를 일부러 바꾸자 둘 다 찾아냄 |
| 2026-12-30 | 개발 장비, Docker, SQLite | 시드 데이터에 화면으로 쓴 글·첨부. 회원 7, 글 1001, 첨부 1 | 일치(표 34개, 1027행) |
| 2026-12-30 | 운영 서버(noto.aivance.kr), MySQL 8.0 | 운영 백업을 서버를 멈추고 "복원" 절차로 복원. 회원 11, 글 50008, 댓글 5, 첨부 9 | 일치(표 34개, 224270행, 파일 10개). 재시작 뒤 `/readyz` 정상 |

## 테스트

`app::backup_tests`(백업→변경→대조→복원→일치, `.env` 제외, 마이그레이션 버전 거부, 관리 화면 권한·중복 요청·멱등)가 MySQL·PostgreSQL 에서 돈다. 복원은 임시 디렉터리를 root 로 쓰는 임시 스키마에서만 실행되어 파괴적이지 않으므로 CI 에서도 같이 돌아간다. `ainoto-restore` 바이너리 자체는 얇은 래퍼라 CI 에서 실행하지 않는다.
