# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Users

- **일반 회원 (주 사용자):** 글과 댓글을 활발히 쓰고 읽는 커뮤니티 회원. 모바일 화면 비중이 높다.
- **운영자:** 게시판·회원·테마·스킨을 관리하는 사이트 운영자(1인 웹에이전시 포함). 관리자 화면은 별도 로그인.
- 비회원 방문자(검색·공유 링크로 공개 글을 읽는 사람)는 SEO·공유 기능이 있어 존재하지만, 이번 확정 범위의 주 사용자로는 선택되지 않았다.

## Product Purpose

AINoto는 Rust(AILeno 프레임워크) 기반 SSR 커뮤니티 게시판이다. 회원·다중 게시판·댓글·태그·업로드·운영자 기능을 단일 바이너리로 배포한다. AICreo(CI4/PHP 홈페이지 제작 솔루션)의 기능을 이식해 AICreo 테마를 대체하는 것이 현재 로드맵이다(`docs/ainoto/aicreo-feature-roadmap.md`).

## Positioning

서버에 실행 파일 1개로 뜨는 커뮤니티 게시판. 뷰·CSS·마이그레이션이 바이너리에 임베드된다.

## Operating Context

- 서버 렌더링(MiniJinja) 위주, 클라이언트 JS는 최소.
- 게시판별 읽기·쓰기·댓글 권한과 목록 스킨(`list`, `blog`, 그리고 #148에서 `gallery`, `faq` 추가 중)을 운영자가 선택한다.
- 활성 테마(1개)가 `layouts/base.html`·`css/style.css`로 사이트 전체를 덮어쓸 수 있다. 스킨은 게시판 목록 화면만 바꾼다.

## Capabilities and Constraints

- 스킨은 목록 화면만 바꾼다. 상세 화면(`board/show.html`)은 스킨과 무관하다.
- 모든 스킨은 같은 컨텍스트(`posts, notices, total, pages, has_search …`)를 쓰고 공지·검색·페이징·비밀글 마스킹을 동일하게 지원해야 한다.
- 런타임 스킨 업로드는 범위 밖. 스킨은 빌드 타임 임베드.
- 프레임워크 코어(`crates/aileno/`)는 수정하지 않는다.

## Brand Commitments

- 테마 오버라이드 호환: 활성 테마의 `base.html`·`css/style.css`가 스킨 CSS를 덮어쓸 수 있어야 한다. 새 화면도 이 구조를 깨지 않는다.

## Evidence on Hand

- 실제 콘텐츠·사용자 데이터·후기·성능 수치는 확인되지 않았다. 지어내지 않는다.
- 기존 토큰과 마크업: `public/css/ainoto.css`(`--accent` 등), `views/board/skin_list.html`, `views/board/skin_blog.html`.

## Product Principles

1. 읽고 쓰는 일이 먼저다. 장식보다 목록의 훑어보기와 글쓰기 접근성.
2. 스킨은 게시판의 성격(표·카드·갤러리·FAQ)에 맞는 목록 구조를 준다. 기능(공지·검색·페이징·권한)은 스킨과 무관하게 같다.
3. 테마가 바꿀 수 있는 구조를 존중한다. 스킨 CSS는 테마 오버라이드와 충돌하지 않게 작성한다.
4. 서버 렌더링과 단일 바이너리 배포 전제를 해치는 의존성을 추가하지 않는다.

## Accessibility & Inclusion

WCAG 2.1 AA 목표(사용자 확정).
