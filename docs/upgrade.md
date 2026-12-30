# 업그레이드 · 롤백

## 한눈에 보기

- 새 버전은 **실행 파일 하나를 바꾸고 재시작**하면 끝난다. 화면·정적 파일·마이그레이션은 실행 파일에 들어 있다.
- `AUTO_MIGRATE=true` 면 기동할 때 새 마이그레이션이 적용된다(미설정이면 운영에서만 켜진다). 적용이 끝나야 요청을 받는다.
- 이전 실행 파일은 DB 에 자기가 모르는 마이그레이션이 있으면 `AUTO_MIGRATE=true` 로는 **기동을 거부**한다. 그래서 파일만 되돌리면 안 되고 아래 절차를 따른다.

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
