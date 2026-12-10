# AINoto 배포 (noto.aivance.kr)

AILeno 와 같은 저장소·같은 서버(`~/AILeno`)를 쓰며 서비스·포트·`.env` 만 따로 둡니다. `main` push 시 `Deploy` 워크플로의 `deploy-ainoto` 잡이 AILeno 배포 뒤에 이어서 실행됩니다.

| 항목 | AILeno | AINoto |
|------|--------|--------|
| 도메인 | leno.aivance.kr | noto.aivance.kr |
| 포트 | 13040 | 13041 |
| 서비스 | `aileno` | `ainoto` |
| 바이너리 | `~/AILeno/bin/aileno` | `~/AILeno/bin/ainoto` |
| `.env` | `~/AILeno/.env` | `~/AILeno/apps/ainoto/.env` |
| 배포 스크립트 | `deploy/deploy.sh` | `deploy/deploy-ainoto.sh` |

## 서버 최초 1회 준비

1. `~/AILeno/apps/ainoto/.env` 를 `apps/ainoto/.env.example` 기반으로 작성합니다. 필수: `APP_ENV=production`, `APP_PORT=13041`, `DATABASE_URL`(AINoto 전용 DB), `JWT_SECRET`(32바이트 이상), `APP_BASE_URL=https://noto.aivance.kr`, `SMTP_HOST`, `SMTP_FROM`. 프록시 뒤이므로 `TRUST_PROXY=true`, `FORCE_HTTPS=true`, `FORCE_HTTPS_HOSTS=noto.aivance.kr` 도 설정합니다.
2. Deploy 워크플로를 한 번 실행해 바이너리를 `bin/` 에 놓습니다(서비스 등록 전이라 재시작 단계에서 실패해도 정상).
3. 서비스 등록 (배포 계정):

```bash
systemctl --user link ~/AILeno/deploy/ainoto.service
```

```bash
systemctl --user enable ainoto
```

```bash
bash ~/AILeno/deploy/deploy-ainoto.sh
```

로그: `journalctl --user -u ainoto`

## 리버스 프록시 (Apache, root 권한 필요)

vhost 원본은 `deploy/ainoto.apache.conf` 입니다. Apache 가 `/etc/apache2` 만 읽으므로 이 단계만 저장소 밖 경로를 씁니다. DNS(`noto.aivance.kr`)와 `*.aivance.kr` 인증서는 leno 와 공용이라 추가 발급이 필요 없습니다.

```bash
sudo ln -s ~/AILeno/deploy/ainoto.apache.conf /etc/apache2/sites-available/noto.aivance.kr.conf
```

```bash
sudo a2ensite noto.aivance.kr && sudo apache2ctl configtest && sudo systemctl reload apache2
```

확인: `curl -fsS https://noto.aivance.kr/readyz`
