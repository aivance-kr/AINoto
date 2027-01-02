# AINoto 설치

빈 Ubuntu 서버 한 대에 AINoto 를 설치하고 운영자로 로그인하기까지의 순서입니다. Docker 와 SQLite 를 쓰므로 DB 서버는 필요 없습니다. 위에서부터 차례로 실행하면 됩니다.

내 컴퓨터에서 써 보기만 하려면 [내 컴퓨터에서 써 보기](#내-컴퓨터에서-써-보기)를 봅니다.

## 1. 요구 사항

시작하기 전에 아래를 모두 준비합니다.

| 항목 | 내용 |
|------|------|
| 서버 | Ubuntu 24.04, `sudo` 를 쓸 수 있는 계정 |
| 도메인 | 서버 IP 를 가리키는 DNS A 레코드 (예: `board.example.com`) |
| 포트 | 서버 방화벽·클라우드 보안 그룹에서 80, 443 허용 |
| 메일 | **필수.** Brevo API 키, 또는 SMTP 호스트·포트·계정. 발신 주소는 메일 서비스에서 인증된 주소여야 합니다 |

메일은 회원 이메일 인증과 비밀번호 재설정에 씁니다. 메일 설정이 없으면 운영 환경 설치가 완료되지 않습니다.

## 2. Docker 와 Caddy 설치

Caddy 는 HTTPS 인증서를 자동으로 발급·갱신하는 리버스 프록시입니다.

```bash
sudo apt-get update && sudo apt-get install -y ca-certificates curl git caddy
```

```bash
curl -fsSL https://get.docker.com | sudo sh
```

## 3. HTTPS 연결

설치 화면에서 비밀번호와 메일 키를 입력하므로 HTTPS 를 먼저 연결합니다. 첫 줄의 도메인만 내 도메인으로 바꿔 실행합니다. 기존 `/etc/caddy/Caddyfile` 은 덮어씁니다.

```bash
DOMAIN=board.example.com
printf '%s {\n\treverse_proxy 127.0.0.1:3000\n}\n' "$DOMAIN" | sudo tee /etc/caddy/Caddyfile
sudo systemctl restart caddy
```

이미 Nginx 나 Apache 를 쓰는 서버라면 Caddy 대신 [다른 리버스 프록시](#다른-리버스-프록시) 설정을 씁니다.

## 4. AINoto 실행

```bash
git clone https://github.com/aivance-kr/AINoto.git
```

```bash
cd AINoto
```

첫 실행은 소스를 컴파일하므로 몇 분 걸립니다.

```bash
sudo docker compose up -d --build
```

설치 코드를 확인합니다.

```bash
sudo docker compose logs ainoto
```

## 5. 설치 화면 입력

브라우저에서 `https://내도메인` 을 열고 안내를 확인한 뒤 값을 입력합니다.

| 항목 | 입력 값 |
|------|---------|
| 설치 코드 | 4번에서 확인한 코드 |
| 사이트명 | 화면에 표시할 이름 |
| 서비스 주소 | `https://내도메인` (끝에 `/` 없이) |
| 실행 환경 | **운영** |
| 리버스 프록시 뒤에서 실행 | 체크 |
| DB 파일 경로 | 기본값 그대로 |
| 기본 게시판 | 게시판 이름. 주소는 `/b/free` |
| 운영자 계정 | 이메일과 비밀번호(8~72자) |
| 메일 | Brevo 는 API 키와 발신 주소, SMTP 는 호스트·포트·사용자·비밀번호·암호화 방식과 발신 주소 |

**설치**를 누르면 DB 와 운영자 계정이 만들어지고 서버가 자동으로 시작됩니다.

## 6. 첫 로그인과 메일 확인

1. `https://내도메인/admin/login` 에서 운영자 계정으로 로그인합니다.
2. `https://내도메인/password/forgot` 에 운영자 이메일을 입력해 재설정 메일이 오는지 확인합니다. 설치 화면은 메일 값이 비었는지만 검사하고 실제로 보내 보지는 않습니다.
3. 메일이 오지 않으면 로그에서 원인을 확인하고 [설정 변경](#설정-변경)으로 고칩니다.

   ```bash
   sudo docker compose logs --tail 50 ainoto
   ```

글을 쓰려면 `https://내도메인/login` 에서 같은 계정으로 한 번 더 로그인합니다. 운영자 화면과 사이트의 로그인은 따로 관리됩니다.

## 7. 운영

아래 명령은 모두 `AINoto` 디렉터리에서 실행합니다.

### 설정 변경

사이트명·로고 같은 값은 운영자 화면의 **사이트 설정**에서 바꿉니다. 메일·주소 같은 값은 `.env` 를 꺼내 고친 뒤 다시 넣습니다.

```bash
sudo docker compose exec -T ainoto cat /data/.env > ainoto.env
```

```bash
vi ainoto.env
```

```bash
sudo docker compose exec -T ainoto sh -c 'cat > /data/.env' < ainoto.env && rm ainoto.env
```

```bash
sudo docker compose restart
```

### 업데이트

DB 마이그레이션은 시작할 때 자동으로 적용됩니다. 먼저 운영자 화면에서 백업을 만들고, 되돌릴 수 있게 지금 이미지를 남겨 둡니다.

```bash
sudo docker tag ainoto:local ainoto:previous
rm -f compose.override.yaml
git pull && sudo docker compose up -d --build
```

문제가 있으면 [upgrade.md](upgrade.md) 의 "Docker 설치 > 롤백" 을 따릅니다.

### 데이터와 백업

`.env`, DB, 업로드 파일은 모두 `ainoto-data` 볼륨(`/data`)에 있습니다. `docker compose down` 으로는 지워지지 않지만 `docker compose down -v` 는 **모두 지웁니다.** `.env` 에는 2단계 인증 암호화 키가 있으니 따로 보관합니다.

백업은 운영자 화면의 **백업**(`/admin/backups`)에서 만들고 내려받습니다. 매일 04:40(서버 시각)에도 자동으로 하나씩 만듭니다([끄는 방법](backup.md#생성보관)). 복원은 서버를 멈추고 실행합니다. 현재 DB 와 업로드 파일이 백업 내용으로 바뀝니다.

```bash
sudo docker compose exec -T ainoto ls storage/backups
```

아래 첫 줄의 파일 이름을 위에서 확인한 이름으로 바꿉니다.

```bash
BACKUP=ainoto-backup-20261230-041334-20f892a2.zip
sudo docker compose stop
sudo docker compose run --rm ainoto ainoto-restore "storage/backups/$BACKUP" --yes
sudo docker compose up -d
```

백업에 들어가는 항목과 복원 리허설 방법은 [backup.md](backup.md) 를 봅니다.

### 운영 점검

운영자 화면의 **대시보드**(`/admin`)에 있는 "운영 점검" 표에서 아래를 확인합니다. 확인하지 못한 항목도 "주의"로 나옵니다.

| 항목 | 주의가 되는 때 |
|------|----------------|
| 디스크 여유 | 여유가 10% 또는 1 GB 보다 적을 때 |
| 마지막 백업 | 완료된 백업이 없거나, 7일이 지났거나, 그 뒤에 시도한 백업이 실패했을 때 |
| 인증서 만료 | 14일보다 적게 남았을 때. 서버가 `APP_BASE_URL` 에 직접 접속해 읽고 1시간 동안 재사용합니다. HTTPS 가 아니면 "해당 없음"입니다 |
| 실패한 작업 | 재시도까지 모두 실패한 메일·웹훅 등이 남아 있을 때. 항목 이름을 누르면 목록(`/admin/jobs`)에서 다시 실행하거나 삭제할 수 있습니다. 링크가 만료된 인증·재설정 메일은 다시 보내지 않습니다 |

메일로도 알림을 받으려면 `.env` 에 받는 주소를 넣고 서버를 다시 시작합니다.

```
OPS_ALERT_EMAIL=ops@example.com
```

- 매시 10분에 점검하고, 항목이 정상에서 주의로 바뀌면 한 통을 보냅니다. 주의가 이어지는 동안에는 다시 보내지 않고, 정상으로 돌아온 뒤 다시 주의가 되면 새로 보냅니다.
- 처음 점검한 결과는 기준으로만 저장합니다. 알림을 켤 때 이미 주의인 항목은 대시보드에서 확인합니다.
- "확인 불가"는 일시적인 조회 실패일 수 있어 메일을 보내지 않습니다.
- 주소를 비우거나 `OPS_ALERT=false` 를 넣으면 꺼집니다. 메일을 설정하지 않은 설치에서는 보내지 않습니다.

## 다른 리버스 프록시

프록시는 한 단계만 두고, `X-Forwarded-For`·`X-Forwarded-Proto` 를 넘겨야 접속 IP 와 HTTPS 를 바르게 판단합니다. 채팅은 웹소켓을 씁니다. 인증서는 미리 발급되어 있어야 합니다.

Nginx:

```nginx
server {
    listen 80;
    server_name board.example.com;
    return 301 https://$host$request_uri;
}

server {
    listen 443 ssl;
    server_name board.example.com;
    ssl_certificate     /etc/letsencrypt/live/board.example.com/fullchain.pem;
    ssl_certificate_key /etc/letsencrypt/live/board.example.com/privkey.pem;

    # .env 의 MAX_BODY_MB 와 맞춘다
    client_max_body_size 20m;

    location / {
        proxy_pass http://127.0.0.1:3000;
        proxy_http_version 1.1;
        proxy_set_header Host $host;
        proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
        proxy_set_header X-Forwarded-Proto $scheme;
        proxy_set_header Upgrade $http_upgrade;
        proxy_set_header Connection "upgrade";
        proxy_read_timeout 1h;
    }
}
```

Apache(2.4.47 이상)는 80 포트를 HTTPS 로 리다이렉트하고, `proxy`, `proxy_http`, `headers`, `ssl` 모듈을 켜고 443 가상 호스트에 아래를 넣습니다.

```apache
ProxyPreserveHost On
RequestHeader set X-Forwarded-Proto "https"
ProxyPass        "/" "http://127.0.0.1:3000/" upgrade=websocket
ProxyPassReverse "/" "http://127.0.0.1:3000/"
```

## 내 컴퓨터에서 써 보기

도메인·HTTPS·메일 없이 확인만 하는 방법입니다. Docker 만 있으면 됩니다. 4번을 실행한 뒤(Docker Desktop 은 `sudo` 없이) <http://127.0.0.1:3000> 을 열어 5번과 다르게 아래처럼 입력합니다.

- 서비스 주소: `http://127.0.0.1:3000`
- 실행 환경: **개발**
- 리버스 프록시: 체크 해제
- 메일 발송 방식: **설정 안 함** (인증·재설정 메일은 로그로만 출력됩니다)

이 상태로 외부에 공개하지 않습니다. 운영할 때는 서버에 1번부터 새로 설치합니다.

## 데스크톱 환경 (내 PC·사내망)

메일 서버 없이 내 PC 나 사내망에서 계속 쓰는 설치입니다. 비밀값 검사 같은 보안 기본값은 운영과 같고 메일만 선택입니다. **인터넷 공개는 지원하지 않습니다.** 공개하려면 실행 환경을 **운영**으로 새로 설치하세요.

설치 화면에서 아래처럼 입력합니다.

- 서비스 주소: `http://127.0.0.1:3000` (사내망에서 함께 쓰면 `http://<이 PC 의 IP>:3000`). `https://` 는 쓸 수 없습니다
- 실행 환경: **데스크톱(내 PC·사내망 전용)**
- 리버스 프록시: 체크 해제
- 메일 발송 방식: **설정 안 함** (메일을 쓰려면 Brevo·SMTP 를 골라도 됩니다)

메일을 설정하지 않으면 다음이 달라집니다.

| 기능 | 동작 |
|------|------|
| 회원가입 | 신청 상태로 남습니다. 운영자가 회원 관리 → 회원 → 수정에서 상태를 **활성**으로 바꾸면 로그인할 수 있습니다 |
| 비밀번호 찾기 | 회원이 직접 요청할 수 없습니다. 운영자가 회원 상세의 **비밀번호 재설정 링크 만들기**로 링크를 만들어 전합니다(1시간, 한 번) |
| 뉴스레터 | 구독을 받지 않습니다 |

- 재설정 링크는 서비스 주소로 만들어집니다. 다른 PC 의 회원에게 전하려면 서비스 주소가 그 PC 에서 열리는 주소여야 합니다.
- 운영자 계정에는 재설정 링크를 만들 수 없습니다. 운영자 비밀번호는 따로 보관하세요.
- 회원의 역할을 바꾸면 그 회원에게 만들어 둔 재설정 링크는 무효가 됩니다. 역할을 바꿀 때는 운영자 본인의 현재 비밀번호를 다시 입력해야 합니다.
- 소셜 로그인을 설정하면 그 회원은 승인 없이 바로 활성 상태로 가입됩니다.
- 운영자가 승인한 회원은 이메일 주인인지 확인된 것이 아니므로, 같은 이메일의 소셜 로그인이 자동으로 연결되지 않습니다. 비밀번호로 로그인한 뒤 소셜 연동 화면에서 직접 연결하세요.
- http 로 주고받는 내용은 암호화되지 않습니다. 믿을 수 있는 망에서만 쓰세요.

## 문제 해결

| 증상 | 확인할 것 |
|------|-----------|
| 브라우저에 인증서 오류 | DNS 가 서버 IP 를 가리키는지, 80·443 이 열렸는지 확인하고 `sudo journalctl -u caddy -n 50` 을 봅니다 |
| 502 | 컨테이너가 아직 시작 중이거나 멈췄습니다. `sudo docker compose ps`, `sudo docker compose logs --tail 50 ainoto` |
| `운영 환경에서는 메일 설정이 필요합니다` | 메일 발송 방식을 Brevo 또는 SMTP 로 고르고 값을 채웁니다 |
| `No space left on device` | 디스크가 찼습니다. `df -h` 로 확인하고 `sudo docker builder prune` 으로 빌드 캐시를 지웁니다 |
| 3000 포트가 이미 사용 중 | `AINOTO_PORT=8080 sudo -E docker compose up -d` 처럼 바꾸고 프록시의 포트도 맞춥니다 |
| 처음부터 다시 설치 | `sudo docker compose down -v` 뒤 4번부터. 데이터가 모두 지워집니다 |

## 설치 확인 기록

2026-12-30, 이 문서의 명령을 빈 Ubuntu 24.04 에서 차례로 실행했습니다(`dev` 2b669fa, arm64 10코어·메모리 8GB, 컨테이너로 만든 테스트 서버).

| 단계 | 누적 시간 |
|------|-----------|
| 패키지·Caddy 설치 | 11초 |
| Docker 설치 | 24초 |
| 소스 받기 | 25초 |
| 빌드 후 설치 화면 표시 | 2분 39초 |

- 설치 화면 입력은 스크립트로 했고, 제출 2초 뒤 서버가 떠 운영자 로그인까지 됐습니다. 사람이 입력하는 시간은 재지 않았습니다.
- 메일 없이 운영 환경을 고르면 설치가 거부되는 것, SMTP 재설정 메일 수신, 설정 변경, 업데이트, 포트 변경, 백업·복원을 확인했습니다.
- Caddy·Nginx·Apache 각각에서 로그인 화면과 5MB 첨부 업로드를 확인했습니다.
- 확인하지 못한 것: 공인 도메인의 인증서 발급(로컬 인증서로 대신함), Brevo 발송, 저사양 서버의 빌드 시간. 코어가 적으면 빌드가 훨씬 오래 걸릴 수 있습니다.
