//! 접근성(KWCAG 2.2 AA) 자동 점검 (이슈 #152). 검사 항목과 자동/수동의 경계는 `docs/ainoto/accessibility.md`.
//!
//! 렌더링된 HTML 을 파싱해 단언한다. 새 화면을 만들면 아래 페이지 목록에 경로를 추가한다.
//! 페이지 순회 테스트는 DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, with_app_exclusive, Client};
use crate::app::services::{password_reset, site, theme};
use crate::framework::db::DbPool;
use crate::framework::dialect::{insert_id, query};
use axum::http::StatusCode;
use scraper::{ElementRef, Html, Selector};
use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------------------
// 검사기
// ---------------------------------------------------------------------------

/// 링크 목록만 읽었을 때 목적지를 알 수 없는 문구.
const VAGUE_LINK_TEXT: &[&str] = &[
    "여기",
    "여기를 클릭",
    "여기 클릭",
    "클릭",
    "더보기",
    "더 보기",
    "자세히",
    "자세히 보기",
    "바로가기",
    "링크",
    "here",
    "click here",
    "more",
];

fn sel(css: &str) -> Selector {
    Selector::parse(css).unwrap()
}

fn self_and_ancestors(el: ElementRef) -> impl Iterator<Item = ElementRef> {
    std::iter::once(el).chain(el.ancestors().filter_map(ElementRef::wrap))
}

/// 자신이나 조상이 `aria-hidden="true"` 라 보조기기에 없는 요소.
fn hidden(el: ElementRef) -> bool {
    self_and_ancestors(el).any(|e| e.value().attr("aria-hidden") == Some("true"))
}

fn normalize(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 숨긴 부분을 뺀 글자 + 안쪽 이미지의 대체 텍스트.
fn content_text(el: ElementRef, out: &mut String) {
    for child in el.children() {
        if let Some(t) = child.value().as_text() {
            out.push_str(t);
        } else if let Some(e) = ElementRef::wrap(child) {
            if e.value().attr("aria-hidden") == Some("true") {
                continue;
            }
            if e.value().name() == "img" {
                out.push_str(e.value().attr("alt").unwrap_or(""));
            } else {
                content_text(e, out);
            }
        }
    }
}

/// 접근 가능한 이름: aria-labelledby → aria-label → 내용 → title.
fn name_of(el: ElementRef, ids: &HashMap<String, ElementRef>) -> String {
    if let Some(refs) = el.value().attr("aria-labelledby") {
        let mut out = String::new();
        for target in refs.split_whitespace().filter_map(|id| ids.get(id)) {
            content_text(*target, &mut out);
            out.push(' ');
        }
        return normalize(&out);
    }
    if let Some(label) = el.value().attr("aria-label") {
        return normalize(label);
    }
    let mut out = String::new();
    content_text(el, &mut out);
    let name = normalize(&out);
    if name.is_empty() {
        normalize(el.value().attr("title").unwrap_or(""))
    } else {
        name
    }
}

/// 태그와 식별에 쓸 속성만 짧게 적는다.
fn describe(el: ElementRef) -> String {
    let mut s = format!("<{}", el.value().name());
    for attr in ["id", "name", "type", "class", "href", "src"] {
        if let Some(v) = el.value().attr(attr) {
            s.push_str(&format!(" {attr}=\"{v}\""));
        }
    }
    s.push('>');
    s
}

/// `tabindex` 를 빼고 봤을 때 키보드 포커스를 받는 요소.
fn natively_focusable(el: ElementRef) -> bool {
    match el.value().name() {
        "a" => el.value().attr("href").is_some(),
        "input" => el.value().attr("type") != Some("hidden"),
        "button" | "select" | "textarea" | "summary" => true,
        _ => false,
    }
}

fn tabindex(el: ElementRef) -> Option<i32> {
    el.value().attr("tabindex").and_then(|v| v.parse().ok())
}

/// 위반 목록. 비어 있으면 통과.
fn audit(html: &str) -> Vec<String> {
    let doc = Html::parse_document(html);
    let all: Vec<ElementRef> = doc.select(&sel("*")).collect();
    let mut out = Vec::new();

    // 중복 id 는 label·aria 참조를 깨뜨린다
    let mut ids: HashMap<String, ElementRef> = HashMap::new();
    for el in &all {
        if let Some(id) = el.value().attr("id") {
            if ids.insert(id.to_string(), *el).is_some() {
                out.push(format!("중복 id: {id}"));
            }
        }
    }

    // 문서 언어·제목
    if doc
        .select(&sel("html"))
        .next()
        .and_then(|h| h.value().attr("lang"))
        .is_none_or(str::is_empty)
    {
        out.push("html 에 lang 없음".into());
    }
    if doc
        .select(&sel("head > title"))
        .next()
        .is_none_or(|t| normalize(&t.text().collect::<String>()).is_empty())
    {
        out.push("title 없음".into());
    }

    // 폼 입력의 레이블
    let labels: Vec<ElementRef> = doc.select(&sel("label")).collect();
    let mut labelled: HashSet<String> = HashSet::new();
    for l in &labels {
        let mut text = String::new();
        content_text(*l, &mut text);
        if let (Some(id), false) = (l.value().attr("for"), normalize(&text).is_empty()) {
            labelled.insert(id.to_string());
        }
    }
    for el in doc.select(&sel("input, select, textarea")) {
        let kind = el.value().attr("type").unwrap_or("text");
        if el.value().name() == "input" && ["hidden", "submit", "button", "reset"].contains(&kind) {
            continue;
        }
        let by_for = el
            .value()
            .attr("id")
            .is_some_and(|id| labelled.contains(id));
        let by_wrap = self_and_ancestors(el).skip(1).any(|a| {
            let mut text = String::new();
            content_text(a, &mut text);
            a.value().name() == "label" && !normalize(&text).is_empty()
        });
        let by_aria = ["aria-label", "aria-labelledby"]
            .iter()
            .any(|a| el.value().attr(a).is_some())
            && !name_of(el, &ids).is_empty();
        if !(by_for || by_wrap || by_aria) {
            out.push(format!("레이블 없는 입력: {}", describe(el)));
        }
    }
    let controls = sel("input:not([type=hidden]), select, textarea");
    for l in &labels {
        let ok = match l.value().attr("for") {
            Some(id) => ids.get(id).is_some_and(|c| controls.matches(c)),
            None => l.select(&controls).next().is_some(),
        };
        if !ok {
            out.push(format!(
                "가리키는 입력이 없는 label: {}",
                normalize(&l.text().collect::<String>())
            ));
        }
    }

    // 대체 텍스트
    for img in doc.select(&sel("img, input[type=image]")) {
        if img.value().attr("alt").is_none() {
            out.push(format!("alt 없는 이미지: {}", describe(img)));
        }
    }

    // 링크·버튼의 이름
    for el in doc.select(&sel("a[href], button, summary")) {
        if hidden(el) {
            continue;
        }
        let name = name_of(el, &ids);
        if name.is_empty() {
            out.push(format!("이름 없는 링크·버튼: {}", describe(el)));
        } else if el.value().name() == "a"
            && VAGUE_LINK_TEXT.contains(&name.trim_end_matches(['.', '…', '>', '→', ' ']))
        {
            out.push(format!("맥락 없는 링크 문구 \"{name}\": {}", describe(el)));
        }
    }

    // 키보드 이동
    let reachable_hrefs: HashSet<&str> = doc
        .select(&sel("a[href]"))
        .filter(|a| !hidden(*a) && tabindex(*a).is_none_or(|t| t >= 0))
        .filter_map(|a| a.value().attr("href"))
        .collect();
    for el in &all {
        let el = *el;
        let index = tabindex(el);
        if index.is_some_and(|t| t > 0) {
            out.push(format!("양수 tabindex: {}", describe(el)));
        }
        if !natively_focusable(el) {
            continue;
        }
        let removed = index.is_some_and(|t| t < 0);
        match (removed, hidden(el)) {
            (true, false) => out.push(format!("키보드로 갈 수 없음: {}", describe(el))),
            (false, true) => out.push(format!(
                "aria-hidden 안에서 포커스를 받음: {}",
                describe(el)
            )),
            // 장식용 중복 링크만 뺄 수 있다: 같은 목적지로 가는 다른 링크가 있어야 한다
            (true, true) => {
                if let Some(href) = el.value().attr("href") {
                    if !reachable_hrefs.contains(href) {
                        out.push(format!("대신할 링크 없이 숨긴 링크: {}", describe(el)));
                    }
                }
            }
            (false, false) => {}
        }
    }

    // 반복 영역 건너뛰기
    let main_id = doc
        .select(&sel("main"))
        .next()
        .and_then(|m| m.value().attr("id"));
    let first = all
        .iter()
        .copied()
        .find(|el| natively_focusable(*el) && !hidden(*el) && tabindex(*el).is_none_or(|t| t >= 0));
    let skips = first
        .and_then(|a| a.value().attr("href"))
        .and_then(|h| h.strip_prefix('#'));
    if main_id.is_none() || skips != main_id {
        out.push("첫 포커스 요소가 본문(main)으로 가는 건너뛰기 링크가 아님".into());
    }

    // 제목 구조
    let mut previous = 0;
    let mut h1 = 0;
    for h in doc.select(&sel("h1, h2, h3, h4, h5, h6")) {
        let level: u32 = h.value().name()[1..].parse().unwrap();
        h1 += u32::from(level == 1);
        if level > previous + 1 {
            out.push(format!("제목 단계 건너뜀: h{previous} → h{level}"));
        }
        previous = level;
    }
    if h1 != 1 {
        out.push(format!("h1 이 {h1}개"));
    }

    out
}

// ---------------------------------------------------------------------------
// 검사기 자체의 테스트: 위반이 있으면 실제로 깨지는지
// ---------------------------------------------------------------------------

fn page(body: &str) -> String {
    format!(
        "<!DOCTYPE html><html lang=\"ko\"><head><title>t</title></head><body>\
         <a href=\"#m\">본문 바로가기</a><main id=\"m\" tabindex=\"-1\"><h1>제목</h1>{body}</main></body></html>"
    )
}

#[test]
fn audit_accepts_accessible_markup() {
    let ok = page(
        r##"<h2>소제목</h2>
        <label for="a">이름</label><input id="a">
        <label><input type="checkbox"> 동의</label>
        <textarea aria-label="내용"></textarea>
        <input type="hidden" name="t"><button>저장</button>
        <a href="/p" tabindex="-1" aria-hidden="true"><img src="x" alt=""></a><a href="/p">글 제목</a>
        <a href="/q"><img src="y" alt="로고"></a>
        <div style="position:absolute" aria-hidden="true"><label for="w">웹사이트</label><input id="w" tabindex="-1"></div>"##,
    );
    assert_eq!(audit(&ok), Vec::<String>::new());
}

#[test]
fn audit_reports_each_violation() {
    for (body, expected) in [
        (r#"<input id="a" placeholder="이름">"#, "레이블 없는 입력"),
        (
            r#"<label for="a"> </label><input id="a">"#,
            "레이블 없는 입력",
        ),
        (r#"<select name="s"></select>"#, "레이블 없는 입력"),
        (r#"<label>이벤트</label>"#, "가리키는 입력이 없는 label"),
        (r#"<img src="x">"#, "alt 없는 이미지"),
        (
            r#"<button><span aria-hidden="true">✕</span></button>"#,
            "이름 없는 링크·버튼",
        ),
        (
            r#"<a href="/x"><img src="x" alt=""></a>"#,
            "이름 없는 링크·버튼",
        ),
        (r#"<a href="/x">여기</a>"#, "맥락 없는 링크 문구"),
        (r#"<a href="/x">더보기 →</a>"#, "맥락 없는 링크 문구"),
        (
            r#"<a href="/x" tabindex="-1">글</a>"#,
            "키보드로 갈 수 없음",
        ),
        (r#"<button tabindex="3">저장</button>"#, "양수 tabindex"),
        (
            r#"<div aria-hidden="true"><a href="/x">글</a></div>"#,
            "aria-hidden 안에서 포커스",
        ),
        (
            r#"<a href="/x" tabindex="-1" aria-hidden="true">글</a>"#,
            "대신할 링크 없이",
        ),
        (r#"<p id="d"></p><p id="d"></p>"#, "중복 id"),
        ("<h3>건너뜀</h3>", "제목 단계 건너뜀"),
        ("<h1>또</h1>", "h1 이 2개"),
    ] {
        let found = audit(&page(body));
        assert!(
            found.iter().any(|v| v.contains(expected)),
            "{body} → {found:?} 에 '{expected}' 없음"
        );
    }
    let bare = audit("<html><body><a href=\"/\">홈</a><main><p></p></main></body></html>");
    for expected in ["lang 없음", "title 없음", "건너뛰기 링크", "h1 이 0개"] {
        assert!(bare.iter().any(|v| v.contains(expected)), "{bare:?}");
    }
}

// ---------------------------------------------------------------------------
// 실제 화면 순회
// ---------------------------------------------------------------------------

/// 페이지를 모아 두고 한 번에 보고한다.
#[derive(Default)]
struct Report(Vec<String>);

impl Report {
    fn check(&mut self, what: &str, status: StatusCode, body: &str) {
        assert_eq!(status, StatusCode::OK, "{what}: {body}");
        self.0
            .extend(audit(body).into_iter().map(|v| format!("{what}: {v}")));
    }

    /// `marker` 는 빈 화면을 검사하고 통과하는 일을 막는다.
    async fn get(&mut self, c: &mut Client, path: &str, marker: &str) {
        let r = c.get(path).await;
        assert!(
            r.body.contains(marker),
            "{path} 에 '{marker}' 없음: {}",
            r.body
        );
        self.check(path, r.status, &r.body);
    }

    fn finish(self) {
        assert!(self.0.is_empty(), "접근성 위반:\n{}", self.0.join("\n"));
    }
}

async fn exec(pool: &DbPool, sql: &str) {
    query(sqlx::AssertSqlSafe(sql)).execute(pool).await.unwrap();
}

struct Seed {
    member: i64,
    post: i64,
    revision: i64,
    series: i64,
    redirect: i64,
    webhook: i64,
    file: i64,
    plugin: i64,
    board: i64,
}

/// 모든 화면에 내용이 보이도록 채운다: 스킨 4종, 공지·일반·잠긴 글, 썸네일, 태그, 댓글, 첨부 등.
async fn seed(pool: &DbPool) -> Seed {
    let admin = add_user(pool, "root@test.dev", "active").await;
    let image = insert_id(
        "INSERT INTO files (user_id, kind, original_name, path, size) \
         VALUES (?, 'image', 'a.png', '/public/uploads/a.png', 10)",
    )
    .bind(admin)
    .fetch(pool)
    .await
    .unwrap() as i64;
    exec(
        pool,
        &format!("UPDATE users SET role = 'admin' WHERE id = {admin}"),
    )
    .await;
    let member = add_user(pool, "m@test.dev", "active").await;

    let mut board = 0;
    let mut post = 0;
    for skin in ["list", "blog", "gallery", "faq"] {
        let bid = insert_id(
            "INSERT INTO boards (slug, name, description, per_page, perm_read, perm_write, skin) \
             VALUES (?, ?, '설명', 2, 'all', 'member', ?)",
        )
        .bind(skin)
        .bind(skin)
        .bind(skin)
        .fetch(pool)
        .await
        .unwrap() as i64;
        let mut ids = Vec::new();
        for (title, thumb, notice, secret) in [
            ("보통 글", None, false, false),
            ("그림 글", Some(image), false, false),
            ("셋째 글", None, false, false),
            ("잠긴 글", None, false, true),
            ("알림 글", None, true, false),
        ] {
            let id = insert_id(
                "INSERT INTO posts (board_id, user_id, title, content, summary, thumbnail_file_id, is_notice, is_secret, \
                 comment_count, view_count, like_count) VALUES (?, ?, ?, '<p>본문</p>', '요약', ?, ?, ?, 1, 3, 1)",
            )
            .bind(bid)
            .bind(admin)
            .bind(title)
            .bind(thumb)
            .bind(notice)
            .bind(secret)
            .fetch(pool)
            .await
            .unwrap() as i64;
            ids.push(id);
        }
        if skin == "list" {
            board = bid;
            post = ids[0];
        }
    }

    exec(pool, "INSERT INTO tags (name) VALUES ('태그')").await;
    exec(
        pool,
        &format!("INSERT INTO post_tags (post_id, tag_id) SELECT {post}, id FROM tags"),
    )
    .await;
    for status in ["approved", "pending"] {
        exec(
            pool,
            &format!(
                "INSERT INTO comments (post_id, user_id, content, status) VALUES ({post}, {member}, '댓글 {status}', '{status}')"
            ),
        )
        .await;
    }
    // 휴지통
    let trashed = insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary, deleted_at) \
         VALUES (?, ?, '버린 글', '<p>x</p>', '', CURRENT_TIMESTAMP)",
    )
    .bind(board)
    .bind(admin)
    .fetch(pool)
    .await
    .unwrap();
    exec(
        pool,
        &format!(
            "INSERT INTO comments (post_id, user_id, content, deleted_at) VALUES ({post}, {member}, '버린 댓글 {trashed}', CURRENT_TIMESTAMP)"
        ),
    )
    .await;

    let revision = insert_id(
        "INSERT INTO post_revisions (post_id, user_id, title, content) VALUES (?, ?, '옛 제목', '<p>옛 본문</p>')",
    )
    .bind(post)
    .bind(admin)
    .fetch(pool)
    .await
    .unwrap() as i64;
    let series =
        insert_id("INSERT INTO series (user_id, title, description) VALUES (?, '연재', '설명')")
            .bind(admin)
            .fetch(pool)
            .await
            .unwrap() as i64;
    exec(
        pool,
        &format!(
            "INSERT INTO series_posts (series_id, post_id, position) VALUES ({series}, {post}, 1)"
        ),
    )
    .await;
    let redirect = insert_id("INSERT INTO redirects (from_path, to_path) VALUES ('/old', '/new')")
        .fetch(pool)
        .await
        .unwrap() as i64;
    let webhook = insert_id(
        "INSERT INTO webhooks (url, events, secret) VALUES ('https://example.com/h', 'post.created', 's')",
    )
    .fetch(pool)
    .await
    .unwrap() as i64;
    let file = insert_id(
        "INSERT INTO files (post_id, user_id, kind, original_name, path, mime, size) \
         VALUES (?, ?, 'attachment', '문서.pdf', 'uploads/x.pdf', 'application/pdf', 10)",
    )
    .bind(post)
    .bind(admin)
    .fetch(pool)
    .await
    .unwrap() as i64;
    exec(pool, "INSERT INTO blocked_words (word) VALUES ('금칙')").await;
    exec(
        pool,
        "INSERT INTO blocked_ips (ip, reason) VALUES ('203.0.113.7', 'manual')",
    )
    .await;
    let plugin: i64 = crate::framework::dialect::query_scalar("SELECT MIN(id) FROM plugins")
        .fetch_one(pool)
        .await
        .unwrap();

    Seed {
        member,
        post,
        revision,
        series,
        redirect,
        webhook,
        file,
        plugin,
        board,
    }
}

async fn login(c: &mut Client, email: &str) {
    let r = c
        .post("/login", &[("email", email), ("password", "password123")])
        .await;
    assert!(r.status.is_redirection(), "{}", r.body);
}

async fn admin_login(c: &mut Client) {
    let r = c
        .post(
            "/admin/login",
            &[("email", "root@test.dev"), ("password", "password123")],
        )
        .await;
    assert_eq!(r.location(), Some("/admin"));
}

#[tokio::test]
async fn anonymous_pages_are_accessible() {
    with_app(|mut c, pool| async move {
        let s = seed(&pool).await;
        let mut report = Report::default();
        report.get(&mut c, "/", "게시판").await;
        for skin in ["list", "blog", "gallery", "faq"] {
            report.get(&mut c, &format!("/b/{skin}"), "알림 글").await;
            report
                .get(
                    &mut c,
                    &format!("/b/{skin}?q=없는말"),
                    "검색 결과가 없습니다",
                )
                .await;
        }
        // 목록 공용 조각(_post_list)은 표와 카드 두 모양이다
        for skin in ["list", "blog"] {
            report
                .get(&mut c, &format!("/b/{skin}/popular"), "보통 글")
                .await;
        }
        report.get(&mut c, "/b/list/tags", "#태그").await;
        let ym = chrono::Utc::now()
            .with_timezone(&chrono::FixedOffset::east_opt(9 * 3600).unwrap())
            .format("%Y-%m");
        report
            .get(&mut c, &format!("/b/list/archive/{ym}"), "전체")
            .await;
        report
            .get(&mut c, &format!("/b/list/{}", s.post), "댓글 approved")
            .await;
        exec(
            &pool,
            "INSERT INTO pages (slug, title, content, enabled) \
             VALUES ('about', '회사소개', '<h2>소개</h2><p>본문 내용</p>', TRUE)",
        )
        .await;
        report.get(&mut c, "/page/about", "본문 내용").await;
        report.get(&mut c, "/series", "연재").await;
        report
            .get(&mut c, &format!("/series/{}", s.series), "연재")
            .await;
        report.get(&mut c, "/login", "로그인").await;
        report.get(&mut c, "/register", "자동가입 방지").await;
        report.get(&mut c, "/password/forgot", "재설정").await;
        let token = password_reset::issue_reset_token(&pool, s.member)
            .await
            .unwrap();
        report
            .get(
                &mut c,
                &format!("/password/reset?token={token}"),
                "새 비밀번호",
            )
            .await;
        report
            .get(&mut c, "/verify-email/resend", "인증 메일")
            .await;
        report.finish();
    })
    .await;
}

#[tokio::test]
async fn member_pages_are_accessible() {
    with_app(|mut c, pool| async move {
        let s = seed(&pool).await;
        // 작성자(운영자)로 로그인해야 수정·삭제·이력·미리보기 영역이 보인다
        login(&mut c, "root@test.dev").await;
        let mut report = Report::default();
        let post = format!("/b/list/{}", s.post);
        report.get(&mut c, &post, "수정 이력").await;
        report.get(&mut c, "/b/list/write", "예약 발행").await;
        report
            .get(&mut c, &format!("{post}/edit"), "미리보기 링크")
            .await;
        report
            .get(&mut c, &format!("{post}/revisions"), "비교")
            .await;
        report
            .get(
                &mut c,
                &format!("{post}/revisions/{}", s.revision),
                "옛 본문",
            )
            .await;
        report.get(&mut c, "/series", "새 시리즈").await;
        report
            .get(&mut c, &format!("/series/{}", s.series), "삭제")
            .await;
        report
            .get(&mut c, &format!("/series/{}/edit", s.series), "시리즈 수정")
            .await;
        report.get(&mut c, "/me", "닉네임").await;
        report.get(&mut c, "/me/withdraw", "탈퇴").await;

        let r = c.post(&format!("{post}/preview"), &[("days", "7")]).await;
        report.check("미리보기 링크 발급", r.status, &r.body);
        let token = r
            .body
            .split("/p/")
            .nth(1)
            .unwrap()
            .split('"')
            .next()
            .unwrap();
        let token = token.to_string();
        report.get(&mut c, &format!("/p/{token}"), "본문").await;
        report.finish();
    })
    .await;
}

#[tokio::test]
async fn admin_pages_are_accessible() {
    with_app(|mut c, pool| async move {
        let s = seed(&pool).await;
        exec(
            &pool,
            "INSERT INTO chat_rooms (slug, name) VALUES ('lobby', '로비')",
        )
        .await;
        let mut report = Report::default();
        report.get(&mut c, "/admin/login", "운영자 로그인").await;
        admin_login(&mut c).await;
        for (path, marker) in [
            ("/admin".to_string(), "최근 글"),
            ("/admin/settings".into(), "사이트명"),
            ("/admin/menus".into(), "메뉴"),
            ("/admin/pages".into(), "페이지"),
            ("/admin/pages/new".into(), "슬러그"),
            ("/admin/boards".into(), "게시판 관리"),
            ("/admin/boards/new".into(), "스킨"),
            (format!("/admin/boards/{}/edit", s.board), "스킨"),
            (
                format!("/admin/boards/{}/delete", s.board),
                "되돌릴 수 없습니다",
            ),
            ("/admin/members".into(), "m@test.dev"),
            (format!("/admin/members/{}", s.member), "강제 탈퇴"),
            (format!("/admin/members/{}/edit", s.member), "역할"),
            (format!("/admin/members/{}/withdraw", s.member), "익명화"),
            ("/admin/posts".into(), "보통 글"),
            ("/admin/media".into(), "문서.pdf"),
            (format!("/admin/media/{}/delete", s.file), "문서.pdf"),
            ("/admin/comments".into(), "댓글 pending"),
            ("/admin/comments?status=approved".into(), "댓글 approved"),
            ("/admin/chat".into(), "채팅 관리"),
            ("/admin/chat/1/edit".into(), "채팅방 수정"),
            ("/admin/words".into(), "금칙"),
            ("/admin/blocked-ips".into(), "203.0.113.7"),
            ("/admin/redirects".into(), "/old"),
            (format!("/admin/redirects/{}/edit", s.redirect), "/old"),
            ("/admin/webhooks".into(), "example.com"),
            (format!("/admin/webhooks/{}/edit", s.webhook), "시크릿 삭제"),
            ("/admin/plugins".into(), "latest-posts"),
            ("/admin/plugins/new".into(), "슬러그"),
            (format!("/admin/plugins/{}", s.plugin), "적용 위치"),
            ("/admin/themes".into(), "활성화"),
            ("/admin/themes/new".into(), "슬러그"),
            ("/admin/trash".into(), "버린 글"),
            ("/admin/trash?type=comment".into(), "버린 댓글"),
            ("/admin/stats".into(), "일별 방문"),
            ("/admin/logs".into(), "활동 로그"),
            ("/admin/totp/setup".into(), "QR"),
        ] {
            report.get(&mut c, &path, marker).await;
        }
        report.finish();
    })
    .await;
}

/// 채팅 화면(이슈 #39). 켜기 설정이 전역 스냅샷이라 단독 실행한다.
#[tokio::test]
async fn chat_pages_are_accessible() {
    with_app_exclusive(|mut c, pool| async move {
        let _reset = crate::app::site_tests::Reset;
        let s = seed(&pool).await;
        site::set_setting(&pool, site::KEY_CHAT_ENABLED, Some("1"))
            .await
            .unwrap();
        site::refresh(&pool).await.unwrap();
        login(&mut c, "root@test.dev").await;
        let mut report = Report::default();
        report.get(&mut c, "/chat", "채팅방 만들기").await;
        exec(
            &pool,
            "INSERT INTO chat_rooms (slug, name, description) VALUES \
             ('lobby', '로비', '자유 대화'), ('quiet', '조용한 방', NULL)",
        )
        .await;
        for i in 0..60 {
            crate::framework::dialect::query(
                "INSERT INTO chat_messages (room_id, user_id, content, client_msg_id) VALUES (1, ?, '안녕하세요', ?)",
            )
            .bind(s.member)
            .bind(format!("{i:036}"))
            .execute(&pool)
            .await
            .unwrap();
        }
        report.get(&mut c, "/chat", "자유 대화").await;
        report.get(&mut c, "/chat/lobby", "이전 메시지 보기").await;
        report
            .get(&mut c, "/chat/quiet", "아직 메시지가 없습니다")
            .await;
        report.finish();
    })
    .await;
}

struct ResetPromo;
impl Drop for ResetPromo {
    fn drop(&mut self) {
        crate::app::services::banner::reset_for_tests();
    }
}

/// 모든 위치의 배너와 팝업(이슈 #154). 전역 뷰 값이므로 단독 실행 테스트에서만 부른다.
async fn seed_banners(pool: &DbPool) {
    exec(
        pool,
        "INSERT INTO banners (kind, title, content, image_path, link_url, position, enabled) VALUES \
         ('banner', '공통 배너', '', '/public/uploads/a.png', 'https://example.com', 'site_top', TRUE), \
         ('banner', '홈 배너', '<p>홈</p>', NULL, '/b/list', 'home_top', TRUE), \
         ('banner', '아래 배너', '<p>아래</p>', NULL, NULL, 'home_bottom', TRUE), \
         ('banner', '게시판 배너', '<p>게시판</p>', NULL, NULL, 'board_top', TRUE), \
         ('popup', '안내 팝업', '<p>팝업 본문</p>', NULL, '/b/list', 'popup', TRUE)",
    )
    .await;
    crate::app::services::banner::refresh(pool).await.unwrap();
}

#[tokio::test]
async fn banner_and_popup_pages_are_accessible() {
    with_app_exclusive(|mut c, pool| async move {
        seed(&pool).await;
        let _reset = ResetPromo;
        seed_banners(&pool).await;
        let mut report = Report::default();
        report.get(&mut c, "/", "안내 팝업").await;
        report.get(&mut c, "/b/list", "게시판 배너").await;
        admin_login(&mut c).await;
        let id: i64 = crate::framework::dialect::query_scalar("SELECT MIN(id) FROM banners")
            .fetch_one(&pool)
            .await
            .unwrap();
        report.get(&mut c, "/admin/banners", "공통 배너").await;
        report.get(&mut c, "/admin/banners/new", "게시 시작").await;
        report
            .get(&mut c, &format!("/admin/banners/{id}/edit"), "현재 이미지")
            .await;
        report.finish();
    })
    .await;
}

/// 내장 테마는 레이아웃을 통째로 바꾸므로 따로 본다. 전역 오버레이를 바꾸므로 단독 실행.
#[tokio::test]
async fn builtin_theme_layouts_are_accessible() {
    // 내장 테마 뷰는 앱 리소스 등록이 있어야 조회된다(theme_tests.rs 와 같다)
    crate::resources::register();
    with_app_exclusive(|mut c, pool| async move {
        seed(&pool).await;
        let _reset = ResetPromo;
        seed_banners(&pool).await;
        let themes: Vec<_> = theme::list(&pool)
            .await
            .unwrap()
            .into_iter()
            .filter(|t| t.slug != "default")
            .collect();
        assert!(!themes.is_empty());
        let mut report = Report::default();
        for t in themes {
            assert!(theme::activate(&pool, t.id).await.unwrap());
            let r = c.get("/b/list").await;
            let css = format!("themes&#x2f;{}", t.slug);
            let applied = r.body.contains(&css) || r.body.contains(&format!("themes/{}", t.slug));
            assert!(applied, "{} 테마 미적용", t.slug);
            report.check(&format!("{} 테마", t.slug), r.status, &r.body);
        }
        aileno::theme::set_overlay(None);
        report.finish();
    })
    .await;
}
