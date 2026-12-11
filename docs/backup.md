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
- 실패하면 목록에 "실패"와 사유가 남고 다른 잡에는 영향이 없다.
- 새벽 04:50 크론(`purge_backups`)이 최근 `BACKUP_KEEP`개(기본 7)만 남기고 지우며, 1시간 넘게 "생성 중"인 행은 실패 처리한다.

## 복원 (CLI 전용, 서버 정지 상태)

화면에는 복원 버튼이 없다. 서버를 멈춘 뒤 앱 디렉터리(`apps/ainoto`)에서 실행한다. `.env` 의 `DATABASE_URL` 을 그대로 쓴다.

```bash
cargo run --release --bin ainoto-restore -- storage/backups/<파일>.zip          # 백업 정보만 보고 종료
cargo run --release --bin ainoto-restore -- storage/backups/<파일>.zip --yes    # 실제 복원
```

동작 순서: ZIP 확인 → 마이그레이션 적용 → 표·컬럼이 현재 DB 와 맞는지 확인 → 압축 해제(허용 경로만) → DB 교체(**한 트랜잭션**: 자식 표부터 삭제, 부모 표부터 삽입, 행 수 검증, PostgreSQL 은 시퀀스 보정) → 업로드 디렉터리 교체.

- 백업의 마이그레이션 버전이 바이너리보다 새로우면 거부한다. 오래된 백업은 마이그레이션을 적용한 뒤 복원한다(백업에 없는 새 컬럼은 기본값).
- DB 단계에서 실패하면 롤백되어 DB 는 그대로다. 압축 해제 임시 파일은 `storage/restore-<시각>/` 에 남는다.
- 기존 업로드 디렉터리는 지우지 않고 `storage/restore-<시각>/old/` 로 옮긴다. 복원 결과를 확인한 뒤 직접 지운다.
- 파일 교체 단계에서 실패하면 DB 는 이미 복원된 상태다. 메시지가 알려 주는 경로에서 수동으로 옮긴다(`new/` 의 디렉터리를 제자리에, 기존 것은 `old/`).
- 복원 후 서버를 올리면 모든 세션이 비어 있어 다시 로그인해야 한다.

## 테스트

`app::backup_tests`(백업→변경→복원→일치, `.env` 제외, 마이그레이션 버전 거부, 관리 화면 권한·중복 요청·멱등)가 MySQL·PostgreSQL 에서 돈다. 복원은 임시 디렉터리를 root 로 쓰는 임시 스키마에서만 실행되어 파괴적이지 않으므로 CI 에서도 같이 돌아간다. `ainoto-restore` 바이너리 자체는 얇은 래퍼라 CI 에서 실행하지 않는다.
