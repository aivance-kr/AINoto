# AINoto
• 국문 슬로건: AILeno의 가벼움 위에 세운 초고속 Rust 기반 게시판 엔진, AINoto
- 영문 슬로건: Write fast, serve lighter — A modern board engine built on AILeno.


AILeno 프레임워크(`aivance-kr/AILeno`, git 태그 `v0.1.0`) 위에서 만든 게시판 엔진.

> 이 저장소의 이력은 `aivance-kr/AILeno` 의 `apps/ainoto` 에서 추출했다.
> 커밋 메시지·코드 주석의 이슈/PR 번호(`#NNN`)는 **AILeno 저장소 기준**이다.

## 개발

```bash
cargo spark serve
cargo test            # TEST_DATABASE_URL 필요 (.githooks/test-db.env.example 참고)
git config core.hooksPath .githooks
```

문서는 `docs/`, 배포는 `docs/book/src/deploy/deployment-ainoto.md`.
