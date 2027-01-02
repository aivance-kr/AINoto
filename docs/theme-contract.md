# 테마 계약

AINoto 테마를 만드는 사람이 믿고 써도 되는 것을 정한다. 여기 적힌 것을 비호환으로 바꾸면 [breaking 기준](releasing.md#테마플러그인-breaking-기준)에 따라 minor 버전을 올리고 릴리즈 노트에 표시한다. 적히지 않은 것은 예고 없이 바뀔 수 있다.

표는 `src/app/contract_tests.rs` 가 읽어 코드·내장 테마 7종과 대조한다.

## 빠른 시작

1. 아래 [예제](#예제)의 두 파일을 만든다.

   ```text
   my-theme/
   ├── views/layouts/base.html
   └── public/css/style.css
   ```

2. `views` 와 `public` 이 ZIP 의 최상위에 오도록 묶는다. 바깥 폴더(`my-theme/`)가 들어가면 거부된다. macOS 가 넣는 `.DS_Store` 도 거부되므로 뺀다.

   ```bash
   cd my-theme && zip -r ../my-theme.zip views public -x '*.DS_Store'
   ```

3. 관리자 화면의 `/admin/themes/new` 에서 올린다. 올린 테마는 꺼진 상태다.
4. `/admin/themes` 에서 활성화한다. 재시작은 필요 없다. 서버가 여러 대면 다른 서버에는 5초쯤 뒤에 반영된다.

고친 테마를 같은 슬러그로 다시 올릴 수는 없다. 다른 테마를 활성화하고 기존 것을 지운 뒤 올리거나, 새 슬러그로 올린다.

## 패키지

| 항목 | 규칙 |
|------|------|
| 필수 파일 | `views/layouts/base.html`, `public/css/style.css` |
| 허용 파일 | `views/` 아래 `.html`, `public/` 아래 `.css` `.png` `.jpg` `.jpeg` `.gif` `.webp` `.woff` `.woff2` `.ttf`. 확장자는 소문자만 |
| 거부 | JavaScript, SVG, 숨김 파일, 심볼릭 링크, 대소문자만 다른 중복 이름 |
| 크기 | ZIP 5MB, 파일 200개, 파일 하나 2MB, 압축을 푼 전체 10MB 까지 |
| 템플릿 | UTF-8 이고 MiniJinja 문법 오류가 없어야 한다 |
| 슬러그 | 영소문자·숫자·하이픈 2~40자. `default` 와 이미 있는 슬러그는 쓸 수 없다 |
| 버전 | 20자까지의 표시용 글자. AINoto 가 해석하거나 비교하지 않는다 |

대체할 수 없는 템플릿: `views/admin/` 전체, `views/layouts/admin.html`, `views/_antispam.html`. ZIP 에 있으면 업로드가 거부된다.

## 템플릿 구조

- 화면을 그릴 때 테마의 `views/` 에서 먼저 찾고, 없으면 기본 템플릿을 쓴다. 그래서 `layouts/base.html` 하나로 모든 공개 화면이 바뀐다.
- 정적 파일은 `{{ theme_asset('css/style.css') }}` 처럼 `public/` 을 뺀 경로로 부른다. CSS 안의 `url()` 은 그 CSS 파일 기준 상대 경로로 적는다.
- 렌더링이 실패하면 그 화면은 기본 테마로 나오고 서버 로그에 `테마 렌더 실패` 가 남는다. 사이트는 멈추지 않는다.

### base.html 필수 항목

아래 문자열이 **그대로** 있어야 한다. 없어도 업로드는 되지만 오른쪽 기능이 빠진다.

<!-- contract:base -->
| 항목 | 빠지면 |
|------|--------|
| `lang="ko"` | 화면 낭독기가 언어를 잘못 고른다 |
| `name="viewport"` | 휴대폰에서 축소된 화면이 나온다 |
| `{% block title %}` | 화면 제목이 나오지 않는다 |
| `/public/css/ainoto.css` | 공통 스타일이 없다. 테마 CSS 보다 먼저 부른다 |
| `{{ theme_asset('css/style.css') }}` | 테마 CSS 가 적용되지 않는다 |
| `{% block head %}` | 검색·공유용 메타 태그가 빠진다 |
| `hx-headers='{"X-CSRF-TOKEN": "{{ csrf_token() }}"}'` | AIVoca 상담 위젯이 회원을 알아보지 못한다. `body` 태그에 둔다 |
| `class="skip-link" href="#main-content"` | 키보드 사용자가 본문으로 건너뛸 수 없다 |
| `id="main-content"` | 위 링크가 갈 곳이 없다 |
| `site.logo_url` | 관리자가 올린 로고가 나오지 않는다 |
| `{% block nav %}` | 화면이 메뉴를 바꿀 수 없다 |
| `site.menus` | 관리자가 만든 메뉴가 나오지 않는다 |
| `<a href="/me">내 정보</a>` | 회원이 내 정보로 갈 수 없다 |
| `action="/logout" method="POST"` | 로그아웃할 수 없다 |
| `csrf_field()` | 로그아웃 요청이 거부된다 |
| `href="/login"` | 로그인 화면으로 갈 수 없다 |
| `flash.success` | 처리 결과 안내가 나오지 않는다 |
| `flash.error` | 오류 안내가 나오지 않는다 |
| `{% set banner_pos = "site_top" %}{% include "layouts/_banners.html" %}` | 상단 배너가 나오지 않는다 |
| `{% block content %}` | 본문이 나오지 않는다 |
| `site.footer_text` | 관리자가 적은 푸터 문구가 나오지 않는다 |
| `site.sns` | SNS 링크가 나오지 않는다 |
| `{% include "layouts/_popups.html" %}` | 팝업이 나오지 않는다 |
| `/public/js/confirm.js` | 삭제 전 확인 창이 뜨지 않는다. 글을 등록하거나 로그아웃해도 글쓰기 자동 저장본이 브라우저에 남는다 |
| `{% block scripts %}` | 글 편집기 같은 화면별 스크립트가 빠진다 |
| `</body>` | AIVoca 상담 위젯이 들어가지 않는다 |
<!-- /contract -->

### 어디서나 쓸 수 있는 값

| 이름 | 내용 |
|------|------|
| `app_name` | 사이트 이름 |
| `user` | 회원으로 로그인했으면 참. 관리자 로그인만으로는 거짓이다. 참·거짓으로만 쓴다 |
| `flash.success`, `flash.error` | 직전 동작의 안내 문구 |
| `site.logo_url`, `site.footer_text` | 관리자 설정. 비어 있을 수 있다 |
| `site.menus` | `label`, `url`, `external`(새 창 여부) 목록 |
| `site.sns` | `label`, `url` 목록 |
| `csrf_token()`, `csrf_field()` | CSRF 토큰과 숨은 입력란. `csrf_field()` 는 `\| safe` 를 붙인다 |
| `theme_asset(경로)` | 테마 정적 파일 주소 |

`site` 는 설정을 읽기 전에는 없을 수 있으므로 `{% if site is defined and … %}` 로 감싼다. 값은 자동으로 이스케이프된다. `csrf_field()` 말고는 `| safe` 를 붙이지 않는다.

### 화면 템플릿 대체

`views/home/index.html` 처럼 같은 경로의 파일을 넣으면 그 화면만 바꿀 수 있다. 다만 **화면 템플릿이 받는 변수와 파일 이름은 계약이 아니다.** 어느 버전에서든 바뀔 수 있으니 AINoto 를 올릴 때마다 기본 템플릿과 비교한다. 가능하면 CSS 로 해결한다.

`auth/register.html`, `board/show.html`, `board/write.html` 을 대체할 때는 폼 안에 `{% include "_antispam.html" %}` 가 있어야 업로드된다.

## CSS 변수

`ainoto.css` 가 `:root` 에 정의한다. 테마는 필요한 것만 다시 정의한다. 나머지는 기본값을 쓴다.

<!-- contract:vars -->
| 변수 | 용도 |
|------|------|
| `--bg` | 화면 배경 |
| `--surface` | 카드·표·헤더 배경 |
| `--text` | 본문 글자 |
| `--muted` | 보조 글자 |
| `--line` | 테두리와 구분선 |
| `--accent` | 링크와 기본 버튼 |
| `--accent-text` | `--accent` 배경 위의 글자 |
| `--danger` | 오류와 삭제 |
| `--ok` | 성공 |
| `--radius` | 모서리 둥글기 |
| `--max` | 본문 최대 너비 |
<!-- /contract -->

- 색은 `#rgb` 나 `#rrggbb` 로 적는다.
- 명암비 4.5:1 이상을 지킨다: `--text` 와 `--bg`·`--surface`, `--accent-text` 와 `--accent`, 그리고 `--muted`·`--accent`·`--danger`·`--ok` 와 `--surface`.
- 테마가 새로 만든 변수는 테마 CSS 안에서 정의한다. 관리자 화면에는 테마가 적용되지 않는다.

## CSS 클래스

아래 클래스는 이름과 용도를 유지한다. 다른 클래스도 화면에 있지만 계약이 아니다.

<!-- contract:classes -->
| 클래스 | 용도 |
|--------|------|
| `.container` | 가운데 정렬 폭 제한 |
| `.site-header` | 머리말 |
| `.brand` | 로고 링크 |
| `.brand-logo` | 로고 이미지 |
| `.site-nav` | 주 메뉴 |
| `.skip-link` | 본문 바로가기 |
| `.site-footer` | 꼬리말 |
| `.footer-text` | 푸터 문구 |
| `.footer-sns` | SNS 링크 목록 |
| `.sr-only` | 화면 낭독기 전용 글자 |
| `.inline-form` | 한 줄 폼 |
| `.alert` | 안내 상자 |
| `.alert-success` | 성공 안내 |
| `.alert-error` | 오류 안내 |
| `.btn` | 버튼 |
| `.btn-secondary` | 보조 버튼 |
| `.btn-danger` | 삭제 버튼 |
| `.muted` | 보조 글자 |
| `.empty` | 목록이 비었을 때 |
| `.board-card` | 홈의 게시판 카드 |
| `.board-table` | 게시판 목록 표 |
| `.post-card` | 카드형 목록의 글 |
| `.post-content` | 글 본문 |
| `.comment` | 댓글 |
| `.pagination` | 쪽 번호 |
| `.page-link` | 쪽 번호 링크 |
| `.tag` | 태그 |
<!-- /contract -->

## 버전 호환성

- 테마에는 지원 버전을 적는 칸이 없고 AINoto 도 검사하지 않는다. 테마 설명에 확인한 AINoto 버전을 적는다(예: `AINoto 0.2 에서 확인`).
- 같은 minor 안의 patch 업그레이드는 계약을 깨지 않는다.
- 1.0 전에는 minor 업그레이드가 계약을 깰 수 있다. 릴리즈 노트의 "테마·플러그인 호환성" 항목을 먼저 읽는다.
- 필수 항목·변수·클래스가 **추가**되는 것은 breaking 이 아니다. 기존 테마는 그대로 동작하고 새 기능만 빠진다.

## 예제

이 두 파일만으로 동작하는 테마다. 테스트가 이 문서에서 그대로 꺼내 올리고 활성화해 본다.

<!-- contract:example -->
`views/layouts/base.html`

```html
<!DOCTYPE html>
<html lang="ko">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>{% block title %}{{ app_name }}{% endblock %}</title>
    <link rel="icon" href="/public/favicon.svg" type="image/svg+xml">
    <link rel="stylesheet" href="/public/css/ainoto.css">
    <link rel="stylesheet" href="{{ theme_asset('css/style.css') }}">
    {% block head %}{% endblock %}
</head>
<body hx-headers='{"X-CSRF-TOKEN": "{{ csrf_token() }}"}'>
    <a class="skip-link" href="#main-content">본문 바로가기</a>
    <header class="site-header">
        <div class="container">
            <a class="brand" href="/">{% if site is defined and site.logo_url %}<img class="brand-logo" src="{{ site.logo_url }}" alt="{{ app_name }}">{% else %}{{ app_name }}{% endif %}</a>
            <nav class="site-nav" aria-label="주 메뉴">
                {% block nav %}{% if site is defined and site.menus %}{% for m in site.menus %}<a href="{{ m.url }}"{% if m.external %} target="_blank" rel="noopener noreferrer"{% endif %}>{{ m.label }}{% if m.external %}<span class="sr-only"> (새 창)</span>{% endif %}</a>{% endfor %}{% else %}<a href="/">홈</a>{% endif %}{% endblock %}
                {% if user %}
                <a href="/me">내 정보</a>
                <form class="inline-form" action="/logout" method="POST">{{ csrf_field() | safe }}<button type="submit" class="link-btn">로그아웃</button></form>
                {% else %}
                <a href="/login">로그인</a>
                {% endif %}
            </nav>
        </div>
    </header>

    <main class="container" id="main-content" tabindex="-1">
        {% if flash.success %}<div class="alert alert-success" role="status">{{ flash.success }}</div>{% endif %}
        {% if flash.error %}<div class="alert alert-error" role="alert">{{ flash.error }}</div>{% endif %}
        {% set banner_pos = "site_top" %}{% include "layouts/_banners.html" %}
        {% block content %}{% endblock %}
    </main>

    <footer class="site-footer">
        <div class="container">
            {% if site is defined and site.footer_text %}<p class="footer-text">{{ site.footer_text }}</p>{% else %}{{ app_name }}{% endif %}
            {% if site is defined and site.sns %}<ul class="footer-sns">{% for s in site.sns %}<li><a href="{{ s.url }}" target="_blank" rel="noopener noreferrer">{{ s.label }}<span class="sr-only"> (새 창)</span></a></li>{% endfor %}</ul>{% endif %}
        </div>
    </footer>
    {% include "layouts/_popups.html" %}
    <script src="/public/js/confirm.js"></script>
    {% block scripts %}{% endblock %}
</body>
</html>
```

`public/css/style.css`

```css
:root {
  --bg: #f2f7f7; --surface: #fff; --text: #12302f; --muted: #4a6665; --line: #cfe0df;
  --accent: #0f6b66; --accent-text: #fff;
  --radius: 4px; --max: 880px;
  --bar: #12302f;
}
.site-header { background: var(--bar); border-bottom: 0; }
.brand, .site-nav a, .site-nav .link-btn { color: #fff; }
.site-nav a:hover, .site-nav .link-btn:hover { color: #fff; text-decoration: underline; }
.site-nav .link-btn { background: none; border: 0; padding: 8px 2px; font: inherit; cursor: pointer; }
a:focus-visible, button:focus-visible { outline: 3px solid var(--accent); outline-offset: 2px; }
.site-header a:focus-visible, .site-header button:focus-visible { outline-color: #fff; }
.board-card, .post-card { border-radius: var(--radius); }
```
<!-- /contract -->
