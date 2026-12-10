# AINoto 런타임 테마 시스템 설계 (이슈 #116)

## 의도·이유
- AICreo처럼 디자인 테마를 갈아끼워 커뮤니티 사이트의 디자인 변경을 쉽게 한다.
- 관리자가 직접 만든 테마 ZIP을 올리고 **재시작 없이** 전환한다. 외부 제작자 테마는 범위 밖.

## 목표 / 비목표 / 안티목표
- 목표: 테마 ZIP 업로드·목록·활성화·삭제, 템플릿(HTML) 오버라이드, 샘플 3종(dark/violet/spring, AICreo 참고).
- 비목표: 외부 제작자용 샌드박스, 테마 JS 실행, 관리자 화면 테마, 테마 마켓.
- 안티목표: 잘못된 테마가 사이트 전체를 죽이는 것(반드시 기본 테마 폴백), 재시작 요구.

## 제약
- `crates/aileno` 수정은 사용자가 승인함(범위: 뷰 로더·템플릿 환경 캐시·정적 서빙).
- release는 `OnceLock` 환경 + 임베드 로더(`core.rs:235-267`, `assets.rs:10-33`). 런타임 정적 서빙은 `public/uploads/`만(`assets.rs:36-57`), JS·SVG는 차단.
- MySQL 전용, `routes()`는 부작용 금지(초기화는 `main`), zip 크레이트 신규 의존성.
- 다중 인스턴스 가능 → 활성 테마는 DB 저장, 각 인스턴스가 변경을 감지.

## 접근 (선택: A)
- **A. core 테마 오버레이 (선택)**: 로더가 활성 테마를 먼저 찾고 임베드 뷰로 폴백, 환경은 교체 가능 캐시.
- B. 앱 자체 Environment/렌더 헬퍼 — core 무수정이나 컨트롤러 전반 변경·flash/csrf 주입 중복.
- C. CSS 변수 팩 — 레이아웃 변경 불가로 기각.

## 결정된 설계
- 저장: 업로드 테마 템플릿 `storage/themes/<slug>/views/`(비공개), 자산 `public/uploads/themes/<slug>/`(css·이미지·폰트). 샘플 3종은 바이너리 임베드(`themes/<slug>/...`), DB 행 `builtin=1`.
- 해석 순서: 활성 테마 오버레이(디스크 또는 임베드 `themes/<slug>/`) → 기본 임베드 뷰. `layouts/admin.html` 및 `admin/` 템플릿은 오버레이 대상 제외.
- core: 환경을 `RwLock<Arc<Env>>` 로 교체 가능하게 하고, 오버레이 설정 API(활성 slug·디렉터리)와 재생성 호출 제공. 요청 시 DB 버전(활성 테마 id+updated_at) 확인으로 다중 인스턴스 동기화(짧은 TTL 캐시).
- ZIP 규격(AICreo 준용): 필수 `views/layouts/base.html`, `public/css/style.css`; 선택 `public/thumbnail.png`; slug는 `valid_slug`, `default` 예약. views는 `.html`만, public은 css·png·jpg·jpeg·gif·webp·woff·woff2·ttf만.
- 검증: zip-slip(`..`/절대경로/심볼릭 거부), 엔트리 수·개별/총 해제 크기·압축비 상한, 임시 디렉터리에 풀고 rename으로 원자 교체, 템플릿은 MiniJinja 컴파일 검사 통과 필수. 관리자 전용이므로 내용 검열(`<script>` 등)은 하지 않음.
- DB: `themes`(slug unique, name, version, builtin, active, hash, size, created/updated). 활성은 정확히 1개, 없으면 기본(오버레이 없음).
- 관리자 화면(플러그인 #115 복제): 목록, 업로드, 활성화, 삭제(활성·내장 삭제 불가). 활성화 시 환경 재생성. 렌더 오류 시 기본 테마 폴백 + 경고 로그.
- 접근성: 테마 base.html도 skip-link·`<main id="main-content">` 유지(샘플 3종이 준수, 업로드 검증은 안 함).

## 추가 확정 (검토 후 Claude의 판단 — 읽고 틀리면 알려줄 것)
- **대상**: `apps/ainoto`만. `apps/aileno`는 동작 변화 없음(오버레이 미설정 시 기존 경로와 동일해야 하며 회귀 테스트로 확인).
- **다중 인스턴스 파일**: 플러그인(#115, `storage/plugins`)과 같은 전제. 테마 파일은 로컬 디스크/공유 볼륨, DB는 활성 테마 메타만. 파일이 없는 인스턴스는 기본 테마로 폴백+경고. DB blob·오브젝트 스토리지는 하지 않음.
- **오버라이드 범위**: 공개 페이지 템플릿 전부(`admin/`·`layouts/admin.html` 제외)를 오버라이드 가능. 변수 계약은 기존 템플릿이 받는 컨텍스트 그대로. 테마는 일부만 제공해도 되고 없는 템플릿은 기본으로 폴백. 업로드 검증: `layouts/base.html` 필수, 제공된 모든 `.html`은 MiniJinja 컴파일 통과. 샘플 3종은 `layouts/base.html`+CSS만 제공.
- **자산 URL/헬퍼**: 임베드 자산은 기존 `/public/themes/<slug>/...`(앱 `public/` 임베드), 업로드 자산은 `/public/uploads/themes/<slug>/...`. 템플릿은 core가 등록하는 전역 함수 `theme_asset("css/style.css")`로 참조하여 두 경우를 구분하지 않음.
- **기본 상태**: `default`는 `themes` 행(builtin=1, 오버레이 없음)이며 migration에서 active=1로 시드. 샘플 3종도 builtin 행(inactive)으로 시드. 어떤 테마든 `default` 활성화로 원복 가능. `default`는 업로드 slug로 예약.

## 빌더 재량
- core API 정확한 이름·시그니처, 버전 확인 TTL 값, 샘플 3종의 세부 CSS·썸네일, 테스트 구성(플러그인 테스트 패턴 참고), 크기 상한 수치.
