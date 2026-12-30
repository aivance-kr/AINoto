//! 게시판 목록·상세 통합 테스트 (이슈 #75). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::app::services::view_count;
use crate::framework::db::DbPool;
use chrono::NaiveDate;

async fn add_board(pool: &DbPool, slug: &str, skin: &str, perm_list: &str, perm_read: &str) -> i64 {
    crate::framework::dialect::insert_id("INSERT INTO boards (slug, name, skin, per_page, perm_list, perm_read) VALUES (?, ?, ?, 2, ?, ?)")
        .bind(slug)
        .bind(format!("게시판-{slug}"))
        .bind(skin)
        .bind(perm_list)
        .bind(perm_read)
        .fetch(pool)
        .await
        .unwrap()
         as i64
}

async fn add_post(pool: &DbPool, board_id: i64, user_id: i64, title: &str, content: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary) VALUES (?, ?, ?, ?, ?)",
    )
    .bind(board_id)
    .bind(user_id)
    .bind(title)
    .bind(content)
    .bind(format!("요약-{title}"))
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn add_tag(pool: &DbPool, post_id: i64, name: &str) {
    crate::framework::dialect::query(sqlx::AssertSqlSafe(
        crate::framework::dialect::insert_ignore("tags", "name", "?"),
    ))
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
    crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO post_tags (post_id, tag_id) SELECT ?, id FROM tags WHERE {}",
        crate::framework::dialect::eq_ci("name")
    )))
    .bind(post_id)
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
}

async fn views(pool: &DbPool, post_id: i64) -> i32 {
    crate::framework::dialect::query_scalar("SELECT view_count FROM posts WHERE id = ?")
        .bind(post_id)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn login(c: &mut Client, email: &str) {
    let r = c
        .post("/login", &[("email", email), ("password", "password123")])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
}

#[tokio::test]
async fn list_paginates_and_keeps_query_in_links() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        let b = add_board(&pool, "free", "list", "all", "all").await;
        let mut ids = vec![];
        for i in 1..=5 {
            ids.push(add_post(&pool, b, u, &format!("검색글{i}"), "본문").await);
        }
        add_post(&pool, b, u, "다른글", "본문").await;

        // 검색 + 2페이지 (per_page = 2, 검색 결과 5건)
        let r = c
            .get("/b/free?q=%EA%B2%80%EC%83%89&field=title&page=2&junk=1")
            .await;
        assert_eq!(r.status, 200);
        assert!(
            r.body.contains("검색글3") && r.body.contains("검색글2"),
            "{}",
            r.body
        );
        assert!(!r.body.contains("검색글5") && !r.body.contains("다른글"));
        let q = "?q=%EA%B2%80%EC%83%89&amp;field=title&amp;page=2";
        // 상세 링크는 q·field·page 를 유지하고 junk 는 버린다
        assert!(
            r.body.contains(&format!("/b/free/{}{q}", ids[2])),
            "{}",
            r.body
        );
        assert!(!r.body.contains("junk"));
        // 페이지 링크도 검색어·필드를 유지
        assert!(r
            .body
            .contains("?q=%EA%B2%80%EC%83%89&amp;field=title&amp;page=3"));

        // 상세 → 목록 복귀 링크가 같은 쿼리를 가진다
        let r = c
            .get(&format!(
                "/b/free/{}?q=%EA%B2%80%EC%83%89&field=title&page=2",
                ids[2]
            ))
            .await;
        assert_eq!(r.status, 200);
        assert!(
            r.body.contains(&format!(r#"href="/b/free{q}">목록"#)),
            "{}",
            r.body
        );
    })
    .await;
}

#[tokio::test]
async fn search_fields_like_escape_and_limits() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        let b = add_board(&pool, "free", "list", "all", "all").await;
        let p1 = add_post(&pool, b, u, "할인 50%", "일반 본문").await;
        add_post(&pool, b, u, "할인 500", "일반 본문").await;
        let p3 = add_post(&pool, b, u, "제목", "밑줄_포함").await;
        add_post(&pool, b, u, "제목2", "밑줄X포함").await;
        add_tag(&pool, p1, "러스트").await;

        // % 는 리터럴
        let r = c.get("/b/free?q=50%25&field=title").await;
        assert!(
            r.body.contains("할인 50%") && !r.body.contains("할인 500"),
            "{}",
            r.body
        );
        // _ 는 리터럴
        let r = c.get("/b/free?q=_&field=content").await;
        assert!(r.body.contains(&format!("/b/free/{p3}")) && !r.body.contains("제목2"));
        // 태그 검색
        let r = c
            .get("/b/free?q=%EB%9F%AC%EC%8A%A4%ED%8A%B8&field=tag")
            .await;
        assert!(r.body.contains("할인 50%") && !r.body.contains("제목2"));
        // all 은 태그도 포함
        let r = c.get("/b/free?q=%EB%9F%AC%EC%8A%A4%ED%8A%B8").await;
        assert!(r.body.contains("할인 50%") && !r.body.contains("제목2"));
        // 잘못된 field 는 all, 너무 긴 검색어·이상한 page 도 500 이 아니다
        let long = "가".repeat(200);
        for p in [
            "/b/free?q=x&field=bogus".to_string(),
            format!("/b/free?q={long}"),
            "/b/free?page=abc".to_string(),
            "/b/free?page=99999999999".to_string(),
            "/b/free?page=999".to_string(),
        ] {
            assert_eq!(c.get(&p).await.status, 200, "{p}");
        }
    })
    .await;
}

/// 검색은 lower() 없이도 대소문자를 무시한다(이슈 #278: MySQL 콜레이션, PostgreSQL ILIKE).
#[tokio::test]
async fn search_ignores_case_in_title_content_and_tag() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        let b = add_board(&pool, "free", "list", "all", "all").await;
        add_post(&pool, b, u, "Rust Guide", "본문").await;
        add_post(&pool, b, u, "제목A", "Hello World").await;
        let p3 = add_post(&pool, b, u, "제목B", "본문").await;
        add_tag(&pool, p3, "Axum").await;
        for (url, want) in [
            ("/b/free?q=rUST&field=title", "Rust Guide"),
            ("/b/free?q=WORLD&field=content", "제목A"),
            ("/b/free?q=aXUM&field=tag", "제목B"),
            ("/b/free?q=rust", "Rust Guide"),
            ("/b/free?q=hello", "제목A"),
            ("/b/free?q=AXUM", "제목B"),
        ] {
            let r = c.get(url).await;
            assert!(r.body.contains(want), "{url}: {}", r.body);
        }
    })
    .await;
}

/// 건수는 COUNT 를 건너뛰어도 정확하다(이슈 #278). 마지막 페이지·끝을 넘은 페이지·결과 0건.
#[tokio::test]
async fn search_total_is_exact_without_count_query() {
    use crate::app::services::board_search::search;
    use crate::app::services::board_url::ListQuery;
    use crate::app::services::policy::Viewer;
    with_app(|_c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        let b = add_board(&pool, "free", "list", "all", "all").await;
        for i in 0..5 {
            add_post(&pool, b, u, &format!("찾기{i}"), "본문").await;
        }
        add_post(&pool, b, u, "다른글", "본문").await;
        // (검색어, 페이지, 기대 건수, 기대 목록 수) — per_page = 2
        for (q, page, total, len) in [
            ("찾기", "1", 5, 2),
            ("찾기", "2", 5, 2),
            ("찾기", "3", 5, 1),
            ("찾기", "4", 5, 0),
            ("찾기", "99", 5, 0),
            ("없는말", "1", 0, 0),
            ("", "1", 6, 2),
            ("", "3", 6, 2),
            ("", "4", 6, 0),
        ] {
            let lq = ListQuery::parse(Some(q), None, Some(page));
            let (items, t) = search(&pool, b, &lq, 2, Viewer::Guest, false)
                .await
                .unwrap();
            assert_eq!((t, items.len()), (total, len), "q={q} page={page}");
        }
    })
    .await;
}

/// 전문 인덱스(이슈 #279) 경로도 LIKE 와 같은 결과를 낸다.
/// 불용어 글자가 든 영어 단어, 띄어쓰기, 한 글자·기호 검색어, 필드별·태그 합치기, 비밀글 제외.
#[tokio::test]
async fn search_index_path_matches_like_semantics() {
    use crate::app::services::board_search::{search, text_index_for_test};
    use crate::app::services::board_url::ListQuery;
    use crate::app::services::policy::Viewer;
    with_app(|_c, pool| async move {
        // MySQL 8 은 FULLTEXT ngram, PostgreSQL 은 trigram. MariaDB 는 인덱스 없이 LIKE.
        let idx = text_index_for_test(&pool).await;
        #[cfg(feature = "postgres")]
        assert_eq!(idx, "trigram");
        #[cfg(feature = "sqlite")]
        assert_eq!(idx, "none");
        #[cfg(feature = "mysql")]
        {
            let v: String = crate::framework::dialect::query_scalar("SELECT VERSION()")
                .fetch_one(&pool)
                .await
                .unwrap();
            let want = if v.contains("MariaDB") {
                "none"
            } else {
                "fulltext"
            };
            assert_eq!(idx, want, "{v}");
        }

        let u = add_user(&pool, "a@test.dev", "active").await;
        let m = add_user(&pool, "m@test.dev", "active").await;
        let b = add_board(&pool, "free", "list", "all", "all").await;
        add_post(&pool, b, u, "Big Data 입문", "<p>about the platform</p>").await;
        add_post(&pool, b, u, "알파벳 공부", "<p>C++ 와 Rust</p>").await;
        let t = add_post(&pool, b, u, "태그만", "본문").await;
        add_tag(&pool, t, "데이터").await;
        let s = add_post(&pool, b, m, "비밀 데이터 글", "본문").await;
        sqlx::query(sqlx::AssertSqlSafe(crate::framework::dialect::sql(
            "UPDATE posts SET is_secret = TRUE WHERE id = ?",
        )))
        .bind(s)
        .execute(&pool)
        .await
        .unwrap();

        // (검색어, 필드, 열람자, 기대 제목 목록 — 최신순)
        let guest = Viewer::Guest;
        let owner = Viewer::Member(m);
        for (q, field, viewer, want) in [
            ("data", "all", guest, vec!["Big Data 입문"]),
            ("DATA", "title", guest, vec!["Big Data 입문"]),
            ("about", "content", guest, vec!["Big Data 입문"]),
            ("big data", "all", guest, vec!["Big Data 입문"]),
            ("a platform", "content", guest, vec![]),
            ("the platform", "content", guest, vec!["Big Data 입문"]),
            ("알파", "title", guest, vec!["알파벳 공부"]),
            ("알파", "content", guest, vec![]),
            ("C++", "all", guest, vec!["알파벳 공부"]),
            ("공", "all", guest, vec!["알파벳 공부"]),
            ("데이터", "all", guest, vec!["태그만"]),
            ("데이터", "all", owner, vec!["비밀 데이터 글", "태그만"]),
            ("데이터", "title", owner, vec!["비밀 데이터 글"]),
            ("platform", "title", guest, vec![]),
            ("zzznone", "all", guest, vec![]),
        ] {
            let lq = ListQuery::parse(Some(q), Some(field), None);
            let (items, total) = search(&pool, b, &lq, 10, viewer, false).await.unwrap();
            let got: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
            assert_eq!(got, want, "q={q} field={field}");
            assert_eq!(total, want.len() as i64, "q={q} field={field}");
        }

        // 건수가 한 페이지를 넘으면 COUNT 경로도 같은 조건을 쓴다(전체 필드 = 본문 ∪ 태그).
        for i in 0..3 {
            let p = add_post(&pool, b, u, &format!("오메가 {i}"), "본문").await;
            add_tag(&pool, p, "오메가").await;
        }
        let tagged = add_post(&pool, b, u, "태그로만", "본문").await;
        add_tag(&pool, tagged, "오메가").await;
        let lq = ListQuery::parse(Some("오메가"), Some("all"), None);
        let (items, total) = search(&pool, b, &lq, 2, guest, false).await.unwrap();
        assert_eq!((items.len(), total), (2, 4));
        let lq = ListQuery::parse(Some("오메가"), Some("all"), Some("2"));
        let (items, total) = search(&pool, b, &lq, 2, guest, false).await.unwrap();
        let got: Vec<&str> = items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!((got, total), (vec!["오메가 1", "오메가 0"], 4));
    })
    .await;
}

#[tokio::test]
async fn all_skins_render() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        let l = add_board(&pool, "plain", "list", "all", "all").await;
        let g = add_board(&pool, "blogs", "blog", "all", "all").await;
        add_post(&pool, l, u, "표글", "본문").await;
        add_post(&pool, g, u, "카드글", "본문").await;
        let r = c.get("/b/plain").await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("board-table") && r.body.contains("표글"));
        let r = c.get("/b/blogs").await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("post-card") && r.body.contains("요약-카드글"));
        assert!(!r.body.contains("board-table"));
        let ga = add_board(&pool, "gal", "gallery", "all", "all").await;
        let fq = add_board(&pool, "qna", "faq", "all", "all").await;
        add_post(&pool, ga, u, "갤러리글", "본문").await;
        add_post(&pool, fq, u, "FAQ글", "본문").await;
        let r = c.get("/b/gal").await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("gallery-grid") && r.body.contains("갤러리글"));
        assert!(!r.body.contains("board-table") && !r.body.contains("faq-list"));
        let r = c.get("/b/qna").await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("faq-list") && r.body.contains("FAQ글"));
        assert!(!r.body.contains("board-table") && !r.body.contains("gallery-grid"));
    })
    .await;
}

#[tokio::test]
async fn faq_list_embeds_sanitized_content_only_for_faq() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        let evil = r#"<p>FAQ고유본문</p><script>alert(1)</script><img src="/x.png" onerror="alert(2)"><a href="javascript:alert(3)">클릭</a>"#;
        for (slug, skin) in [("qna", "faq"), ("plain", "list"), ("blogs", "blog"), ("gal", "gallery")] {
            let b = add_board(&pool, slug, skin, "all", "all").await;
            let p = add_post(&pool, b, u, "질문", evil).await;
            // 공지도 본문을 펼친다
            crate::framework::dialect::query("UPDATE posts SET is_notice = TRUE WHERE id = ?")
                .bind(p)
                .execute(&pool)
                .await
                .unwrap();
            add_post(&pool, b, u, "일반질문", evil).await;
            let r = c.get(&format!("/b/{slug}")).await;
            assert_eq!(r.status, 200);
            if skin == "faq" {
                assert_eq!(r.body.matches("<p>FAQ고유본문</p>").count(), 2, "공지·일반 모두: {}", r.body);
                let list = r.body.split("faq-list").nth(1).and_then(|t| t.split("</main>").next()).unwrap_or_default();
                for bad in ["<script", "alert(", "onerror", "javascript:"] {
                    assert!(!list.contains(bad), "{bad} 가 남아 있다: {}", r.body);
                }
            } else {
                assert!(!r.body.contains("FAQ고유본문"), "{skin} 에는 본문이 실리면 안 된다");
            }
        }
    })
    .await;
}

#[tokio::test]
async fn faq_list_hides_content_without_read_permission() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        let b = add_board(&pool, "qna", "faq", "all", "member").await;
        add_post(&pool, b, u, "질문", "<p>회원전용본문</p>").await;
        let r = c.get("/b/qna").await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("질문"));
        assert!(!r.body.contains("회원전용본문"), "비회원 목록에 본문 노출");
        login(&mut c, "a@test.dev").await;
        let r = c.get("/b/qna").await;
        assert!(
            r.body.contains("회원전용본문"),
            "회원 목록에는 본문이 있어야 한다"
        );
    })
    .await;
}

#[tokio::test]
async fn not_found_cases() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        let a = add_board(&pool, "aa", "list", "all", "all").await;
        let b = add_board(&pool, "bb", "list", "all", "all").await;
        let pa = add_post(&pool, a, u, "A글", "x").await;
        for p in [
            "/b/nope".to_string(),
            "/b/Bad_Slug".to_string(),
            "/b/aa/abc".to_string(),
            "/b/aa/0".to_string(),
            "/b/aa/99999".to_string(),
            format!("/b/bb/{pa}"), // 다른 게시판의 글
        ] {
            assert_eq!(c.get(&p).await.status, 404, "{p}");
        }
        let _ = b;
    })
    .await;
}

#[tokio::test]
async fn permissions_guest_redirect_member_ok_and_403() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "m@test.dev", "active").await;
        let list = add_board(&pool, "members", "list", "member", "member").await;
        let admin = add_board(&pool, "staff", "list", "admin", "admin").await;
        let p = add_post(&pool, list, u, "회원글", "x").await;
        let pa = add_post(&pool, admin, u, "운영글", "x").await;

        // 비회원 → 로그인으로 (next 에 검색 쿼리 포함)
        let r = c.get("/b/members?q=a&page=2").await;
        let loc = r.location().unwrap().to_string();
        assert!(loc.starts_with("/login?next="), "{loc}");
        assert!(loc.contains("%3Fq%3Da"), "{loc}");
        assert!(c
            .get(&format!("/b/members/{p}"))
            .await
            .location()
            .unwrap()
            .starts_with("/login"));
        assert_eq!(
            views(&pool, p).await,
            0,
            "권한 없는 조회는 카운트하지 않는다"
        );

        login(&mut c, "m@test.dev").await;
        assert_eq!(c.get("/b/members").await.status, 200);
        assert_eq!(c.get(&format!("/b/members/{p}")).await.status, 200);
        // 일반 회원은 운영자 게시판 403
        assert_eq!(c.get("/b/staff").await.status, 403);
        assert_eq!(c.get(&format!("/b/staff/{pa}")).await.status, 403);
        assert_eq!(views(&pool, pa).await, 0);
    })
    .await;
}

#[tokio::test]
async fn detail_counts_once_per_ip_per_day() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        let b = add_board(&pool, "free", "list", "all", "all").await;
        let p = add_post(&pool, b, u, "글", "<p>본문</p>").await;
        let path = format!("/b/free/{p}");
        let r = c.get(&path).await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("조회 1"), "{}", r.body);
        c.get(&path).await;
        assert_eq!(views(&pool, p).await, 1, "같은 IP 같은 날 1회");

        // 서비스 레벨: 다른 IP / 다음 날 / 같은 IP 같은 날
        let d1 = NaiveDate::from_ymd_opt(2026, 12, 9).unwrap();
        let d2 = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        let salt = "s";
        assert!(view_count::record_view(&pool, p, "9.9.9.9", salt, d1)
            .await
            .unwrap());
        assert!(!view_count::record_view(&pool, p, "9.9.9.9", salt, d1)
            .await
            .unwrap());
        assert!(view_count::record_view(&pool, p, "9.9.9.9", salt, d2)
            .await
            .unwrap());
        assert!(view_count::record_view(&pool, p, "8.8.8.8", salt, d1)
            .await
            .unwrap());
        assert_eq!(views(&pool, p).await, 4);

        // 저장된 해시는 64자이고 원문 IP 가 아니다
        let hs: Vec<String> =
            crate::framework::dialect::query_scalar("SELECT ip_hash FROM post_views")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(hs.iter().all(|h| h.len() == 64 && !h.contains('.')));
    })
    .await;
}

#[tokio::test]
async fn purge_removes_rows_older_than_two_days() {
    with_app(|_c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        let b = add_board(&pool, "free", "list", "all", "all").await;
        let p = add_post(&pool, b, u, "글", "x").await;
        let today = NaiveDate::from_ymd_opt(2026, 12, 10).unwrap();
        for (i, d) in ["2026-12-07", "2026-12-08", "2026-12-09", "2026-12-10"]
            .iter()
            .enumerate()
        {
            crate::framework::dialect::query(
                "INSERT INTO post_views (post_id, ip_hash, view_date) VALUES (?, ?, ?)",
            )
            .bind(p)
            .bind(format!("{i:064}"))
            .bind(d.parse::<NaiveDate>().unwrap())
            .execute(&pool)
            .await
            .unwrap();
        }
        assert_eq!(view_count::purge_old(&pool, today).await.unwrap(), 1);
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM post_views")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 3);
    })
    .await;
}

#[tokio::test]
async fn detail_sanitizes_stored_html() {
    with_app(|mut c, pool| async move {
        let u = add_user(&pool, "a@test.dev", "active").await;
        let b = add_board(&pool, "free", "list", "all", "all").await;
        let evil = r#"<p>안전한 본문</p><script>alert(1)</script><img src="/x.png" onerror="alert(2)"><a href="javascript:alert(3)">클릭</a>"#;
        let p = add_post(&pool, b, u, "글", evil).await;
        let r = c.get(&format!("/b/free/{p}")).await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("<p>안전한 본문</p>"), "{}", r.body);
        // 레이아웃의 정적 <script src> 와 구분하려고 본문 영역만 검사한다
        let content = r.body.split("post-content").nth(1).and_then(|t| t.split("</article>").next()).unwrap_or_default();
        for bad in ["<script", "alert(", "onerror", "javascript:"] {
            assert!(!content.contains(bad), "{bad} 가 남아 있다: {}", r.body);
        }
    })
    .await;
}

#[tokio::test]
async fn home_shows_board_card_counts_and_latest_rows_without_secret_posts() {
    with_app(|mut c, pool| async move {
        let uid = add_user(&pool, "writer@test.dev", "active").await;
        let bid = add_board(&pool, "feed-board", "list", "all", "all").await;
        add_post(&pool, bid, uid, "공개 최신글", "본문").await;
        let secret = add_post(&pool, bid, uid, "비밀 제목XYZ", "본문").await;
        crate::framework::dialect::query("UPDATE posts SET is_secret = TRUE WHERE id = ?")
            .bind(secret)
            .execute(&pool)
            .await
            .unwrap();
        let body = c.get("/").await.body;
        assert!(body.contains("board-card"), "게시판 카드");
        assert!(body.contains("글 1개"), "비밀글은 개수에서 제외: {body}");
        assert!(body.contains("공개 최신글"), "최신글 행");
        assert!(body.contains("feed-meta"), "게시판명·작성자·날짜 메타");
        assert!(!body.contains("비밀 제목XYZ"), "비밀글 제목 노출 금지");
    })
    .await;
}

#[tokio::test]
async fn home_lists_only_boards_the_viewer_can_list() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "pub-board", "list", "all", "all").await;
        add_board(&pool, "member-board", "list", "member", "member").await;
        let r = c.get("/").await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("/b/pub-board"));
        assert!(!r.body.contains("/b/member-board"));

        add_user(&pool, "m@test.dev", "active").await;
        login(&mut c, "m@test.dev").await;
        let r = c.get("/").await;
        assert!(r.body.contains("/b/member-board"));
    })
    .await;
}
