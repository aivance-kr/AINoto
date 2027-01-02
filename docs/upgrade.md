# 업그레이드 · 롤백

## 한눈에 보기

- 새 버전은 **실행 파일 하나를 바꾸고 재시작**하면 끝난다. 화면·정적 파일·마이그레이션은 실행 파일에 들어 있다.
- `AUTO_MIGRATE=true` 면 기동할 때 새 마이그레이션이 적용된다(미설정이면 운영에서만 켜진다). 적용이 끝나야 요청을 받는다.
- 이전 실행 파일은 DB 에 자기가 모르는 마이그레이션이 있으면 `AUTO_MIGRATE=true` 로는 **기동을 거부**한다. 그래서 파일만 되돌리면 안 되고 아래 절차를 따른다.
- 올리기 전에 [버전별 안내](#버전별-안내)에서 지금 버전부터 새 버전까지의 구간을 모두 읽는다.

## 운영 서버 (noto.aivance.kr, systemd)

### 업그레이드

1. `/admin/backups` 에서 백업을 만든다. 비호환 마이그레이션(아래 규칙)이 있으면 반드시 만든다.
2. `main` 에 머지하면 Deploy 워크플로가 `deploy/deploy-ainoto.sh` 를 실행한다. 스크립트가 하는 일:
   - 지금 실행 파일(`ainoto`, `ainoto-restore`)을 커밋 번호와 함께 `bin/previous/` 에 보관한다. 한 벌만 둔다.
   - 새 실행 파일로 바꾸고 재시작한 뒤 `/readyz` 를 최대 60초 기다린다.
   - 실패하면 워크플로가 실패로 끝나고 롤백 명령을 알려 준다. 자동으로 되돌리지는 않는다.

헬스체크를 통과하지 못한 실행 파일과 같은 커밋의 재배포는 보관본을 덮지 않는다. 배포가 연달아 실패해도 `bin/previous/` 는 마지막 정상 버전이다.

### 롤백

```bash
bash ~/AINoto/deploy/rollback-ainoto.sh
```

| 그 사이 마이그레이션 | 동작 |
|------|------|
| 없음 | 실행 파일만 되돌린다 |
| 모두 호환 | 스키마는 그대로 두고 실행 파일만 되돌린다. `bin/rollback.env` 로 `AUTO_MIGRATE=false` 를 넘긴다(`.env` 는 고치지 않는다) |
| 비호환 포함 | 아무것도 바꾸지 않고 파일 이름과 사유를 보여 주며 끝난다 |

비호환이면 새 버전의 실행 파일로 그 사이 마이그레이션을 **모두** 내린 뒤 되돌린다. 내린 마이그레이션이 만든 표·컬럼의 데이터는 사라지고, 지웠던 컬럼은 돌아와도 값은 비어 있다. 하는 동안 서비스가 멈춘다.

```bash
bash ~/AINoto/deploy/rollback-ainoto.sh --undo-migrations
```

지워진 값이 필요하면 이어서 업그레이드 전 백업을 [backup.md](backup.md) 의 "복원" 으로 되살린다. 백업 이후에 쓰인 글은 사라진다.

롤백한 뒤에는 문제를 고친 커밋을 `main` 에 머지해 다시 배포한다. 새 배포가 `bin/rollback.env` 를 지워 자동 적용이 다시 켜진다. 코드를 `git revert` 하더라도 **이미 적용된 마이그레이션 파일은 지우지 않는다.** 지우면 새 실행 파일도 기동을 거부한다.

### 수동 롤백

스크립트가 "커밋 기록이 없다" 며 멈췄고 비호환 마이그레이션이 없다는 것을 확인했다면 직접 되돌린다.

```bash
cd ~/AINoto
systemctl --user stop ainoto
cp -p bin/previous/ainoto bin/previous/ainoto-restore bin/
echo "AUTO_MIGRATE=false" > bin/rollback.env
systemctl --user daemon-reload
systemctl --user start ainoto
```

마이그레이션이 도중에 실패해 내리지도 못하면 빈 DB 에 업그레이드 전 백업을 복원한다. 아래는 MySQL·MariaDB 용이고 **지금 DB 를 지운다.** 백업 이후에 쓰인 글은 사라진다. 첫 줄들이 보여 주는 DB 이름과 백업 파일을 확인한 뒤 다음 블록을 실행한다.

```bash
cd ~/AINoto
DB="$(sed -n 's/^DATABASE_URL=//p' .env | tail -n1 | tr -d "\"'" | sed -E 's#^.*/([^/?]+)(\?.*)?$#\1#')"
ZIP="$(ls -t storage/backups/*.zip | head -n1)"
echo "DB=$DB ZIP=$ZIP"
```

```bash
systemctl --user stop ainoto
cp -p bin/previous/ainoto bin/previous/ainoto-restore bin/
rm -f bin/rollback.env
sudo mysql -e "DROP DATABASE \`$DB\`; CREATE DATABASE \`$DB\` CHARACTER SET utf8mb4"
bin/ainoto-restore "$ZIP" --yes && bin/ainoto-restore "$ZIP" --verify && systemctl --user start ainoto
```

## Docker 설치

### 업그레이드

운영자 화면에서 백업을 만든 뒤, 지금 이미지에 이름을 붙여 두고 올린다.

```bash
sudo docker tag ainoto:local ainoto:previous
rm -f compose.override.yaml
git pull && sudo docker compose up -d --build
```

### 롤백

그 사이 마이그레이션이 모두 호환일 때 쓴다. `compose.override.yaml` 은 자동 적용을 끄는 파일이며, 다음 업그레이드 때 위 명령이 지운다.

```bash
sudo docker tag ainoto:previous ainoto:local
printf 'services:\n  ainoto:\n    environment:\n      AUTO_MIGRATE: "false"\n' > compose.override.yaml
sudo docker compose up -d --no-build
```

비호환이 있으면 이미지를 되돌리기 **전에** 새 이미지로 마이그레이션을 내린다. 한 번에 하나씩 내려가므로 그 사이 추가된 개수만큼 실행한다.

```bash
sudo docker compose stop
sudo docker compose run --rm ainoto ainoto migrate:rollback
```

다 내렸으면 자동 적용을 끌 필요 없이 이미지만 되돌린다.

```bash
sudo docker tag ainoto:previous ainoto:local
sudo docker compose up -d --no-build
```

## 소스로 실행

클론한 폴더에서 `cargo spark` 로 띄운 설치다. `.env` 는 그대로 쓴다.

### 업그레이드

1. `/admin/backups` 에서 백업을 만들고 서버를 멈춘다(Ctrl+C).
2. 새 버전을 받아 마이그레이션을 적용하고 띄운다.

   ```bash
   git fetch --tags origin
   git checkout v0.2.0
   cargo spark migrate
   cargo spark serve
   ```

`cargo spark` 는 MySQL·MariaDB 용이다. SQLite 는 `cargo spark-sqlite`, PostgreSQL 은 `cargo run --no-default-features --features postgres --` 로 바꿔 실행한다.

### 롤백

그 사이 마이그레이션이 모두 호환이면 서버를 멈추고 이전 태그로 되돌린다. 이때 `migrate` 는 실행하지 않는다.

```bash
git checkout v0.1.1
AUTO_MIGRATE=false cargo spark serve
```

비호환이 있으면 이전 태그로 가기 **전에** 새 버전에서 `cargo spark migrate:rollback` 을 추가된 개수만큼 실행한다.

## 버전별 안내

구간마다 조치할 것, 달라지는 동작, 마이그레이션을 적는다. 여러 버전을 건너뛰면 오래된 구간부터 차례로 확인하고, 올리는 것은 한 번에 해도 된다.

### v0.2.0 → 다음 버전 (준비 중)

**달라지는 동작**

- 운영자가 회원을 활성으로 바꿔도 이메일 인증된 것으로 기록하지 않는다. 이메일이 인증되지 않은 회원에게는 같은 이메일의 소셜 로그인이 자동으로 연결되지 않는다. 비밀번호로 로그인한 뒤 소셜 연동 화면에서 직접 연결할 수 있다.
- 예약 글이 공개될 때도 `post.created` 웹훅을 보낸다. 글마다 한 번만 보내며, 올리기 전에 이미 공개된 글은 보내지 않는다.

**마이그레이션**: 3건, 호환. 실행 파일만 되돌리는 롤백이 된다.

- `20261230140000_clear_approval_email_verified`: 운영자 승인으로만 채워진 이메일 인증 시각을 비운다. 메일로 인증한 회원과 소셜 가입 회원, 로그인·비밀번호·상태는 그대로다. 지운 시각은 되돌릴 수 없다
- `20261231100000_create_webhook_created_posts`: `post.created` 를 이미 처리한 글을 적는 표를 만들고, 이미 공개된 글을 채운다
- `20270102100000_create_ops_health_states`: 운영 점검 항목의 직전 상태를 적는 표를 만든다. 알림 메일은 `OPS_ALERT_EMAIL` 을 넣어야 나간다

**확인할 것**(소셜 로그인을 쓰는 설치): 메일 인증 없이 승인된 회원 가운데 이미 소셜이 연결된 회원을 찾는다.

```sql
SELECT u.id, u.email, s.provider
FROM users u
JOIN social_accounts s ON s.user_id = u.id
WHERE EXISTS (
  SELECT 1 FROM email_tokens t
  WHERE t.user_id = u.id AND t.kind = 'verify' AND t.used_at IS NULL
)
OR (
  u.password_hash <> ''
  AND NOT EXISTS (SELECT 1 FROM email_tokens t WHERE t.user_id = u.id AND t.kind = 'verify')
);
```

본인이 직접 연결했거나 소셜로 가입한 뒤 비밀번호를 정했을 수도 있으니 결과만으로 문제라고 볼 수는 없다. 본인이 가입한 계정이 아니라고 하면 그 이메일로 비밀번호 찾기를 해 새 비밀번호를 정하게 한다. 먼저 가입한 사람이 알던 비밀번호는 더 쓸 수 없다.

### v0.1.1 → v0.2.0

**조치할 것**

| 대상 | 할 일 |
|------|------|
| 소스로 빌드하는 모든 설치 | Rust 1.94 이상이 필요하다(이전 1.89). `rustup update stable` |
| `APP_ENV` 가 `production` 도 개발용 값(`development`·`dev`·`local`·`test`)도 아닌 설치(예: `staging`, 미설정) | 이제 운영과 같은 `JWT_SECRET` 검사를 받는다. 예시 값이거나 32바이트보다 짧으면 기동을 거부한다. `openssl rand -base64 48` 로 만든 값으로 바꾼다 |
| 인라인 스크립트나 외부 스크립트를 쓰는 테마·페이지 | 새 기본 CSP 가 막는다. 스크립트를 사이트 안의 파일로 옮기거나 `.env` 의 `SECURITY_CSP` 에 직접 정한 정책을 넣는다 |
| `/api/v1/boards` 를 호출하는 프로그램 | 읽기 API 를 없앴다. 404 를 돌려준다 |

**달라지는 동작**

- 로그인한 회원과 운영자는 한 번 로그아웃된다.
- 2단계 인증을 켠 운영자는 사이트 로그인(`/login`)에서도 코드를 입력한다. 한 번 쓴 코드는 다시 쓸 수 없다.
- 이미지·음성·영상 업로드는 파일 내용도 검사한다. 확장자만 바꾼 파일은 거부된다.

**새 설정(선택)**: `SECURITY_CONTACT`, `AIVOCA_SITE_SECRET`. 비워 두면 꺼진다.

**마이그레이션**: 2건, 모두 호환. 실행 파일만 되돌리는 롤백이 된다.

- `20261220100000_add_admin_totp_last_used_step`: 2단계 인증 코드 재사용 방지용 컬럼 추가
- `20261222100000_create_chat`: 채팅용 표 추가. 내장 채팅은 릴리즈 전에 빠져 지금은 쓰지 않는다. 표를 직접 지우지 않는다

**확인한 것**(2026-12-30, 로컬 MySQL): v0.1.1 로 만든 DB 에 새 실행 파일로 마이그레이션을 적용해 기동했고, 그 DB 에서 v0.1.1 도 다시 기동했다.

### v0.1.0 → v0.1.1

조치할 것과 마이그레이션이 없다. `v0.1.0` 은 비공개 저장소에 의존해 새로 빌드할 수 없으므로 바로 최신 버전으로 올린다.

## 마이그레이션 호환성 규칙

**직전 버전의 실행 파일이 새 스키마에서도 읽고 쓸 수 있으면 호환**이다. 되도록 호환으로 만든다.

| 호환 | 비호환 |
|------|--------|
| 표 추가 | 표·컬럼 삭제, 이름 변경 |
| NULL 허용 또는 기본값 있는 컬럼 추가 | 기본값 없는 `NOT NULL` 컬럼 추가 |
| 일반 인덱스 추가 | 타입 변경·축소, `UNIQUE`·`CHECK` 추가 |

1. **표시**: 비호환이면 `*.up.sql` **첫 줄**에 `-- 비호환: 사유` 를 적는다. 롤백 스크립트가 이 줄을 읽는다.
2. 위험한 문장이지만 직전 버전에 영향이 없다면(예: 직전 버전도 쓰지 않는 컬럼 삭제) 첫 줄에 `-- 호환: 사유` 를 적는다.
3. 둘 다 없이 위험한 문장을 쓰면 `cargo test --test migration_compat` 이 실패한다. 데이터의 뜻을 바꾸는 `UPDATE` 는 검사가 잡지 못하니 직접 판단해 표시한다.
4. **삭제·이름 변경은 두 번에 나눈다.** 먼저 새 컬럼을 추가하고 코드가 옛 컬럼을 쓰지 않게 배포한 뒤, 다음 배포에서 옛 컬럼을 지운다. 이러면 두 배포 모두 되돌릴 수 있다.
5. `*.down.sql` 을 항상 함께 만든다. 세 폴더(`migrations`, `migrations-postgres`, `migrations-sqlite`)의 파일 이름은 같아야 한다.
6. 한 번 배포한 마이그레이션 파일은 고치거나 지우지 않는다. 체크섬이 달라지거나 파일이 없으면 기동에 실패한다.

롤백은 직전 버전 하나까지만 지원한다. 더 오래된 버전으로 가려면 그 버전에서 만든 백업을 빈 DB 에 복원한다.
