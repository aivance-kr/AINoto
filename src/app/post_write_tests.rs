//! 글쓰기·수정·삭제 통합 테스트 (이슈 #76). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::db::DbPool;

const PW: &str = "password123";

async fn login(c: &mut Client, email: &str) {
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
}

async fn add_board(pool: &DbPool, slug: &str, perm_write: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_write) VALUES (?, ?, 2, ?)",
    )
    .bind(slug)
    .bind(format!("게시판-{slug}"))
    .bind(perm_write)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn make_admin(pool: &DbPool, id: i64) {
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

async fn post_row(pool: &DbPool, id: i64) -> Option<(String, String, String)> {
    crate::framework::dialect::query_as("SELECT title, content, summary FROM posts WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
        .unwrap()
}

async fn tags_of(pool: &DbPool, post_id: i64) -> Vec<String> {
    let mut v: Vec<String> = crate::framework::dialect::query_scalar(
        "SELECT t.name FROM post_tags pt JOIN tags t ON t.id = pt.tag_id WHERE pt.post_id = ?",
    )
    .bind(post_id)
    .fetch_all(pool)
    .await
    .unwrap();
    // 정렬은 DB 콜레이션에 맡기지 않고 바이트 순으로 한다
    v.sort();
    v
}

async fn last_post_id(pool: &DbPool) -> i64 {
    crate::framework::dialect::query_scalar("SELECT COALESCE(MAX(id), 0) FROM posts")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn write_requires_login_and_write_permission() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free", "member").await;
        add_board(&pool, "notice", "admin").await;
        let r = c.get("/b/free/write").await;
        assert!(r.location().unwrap().starts_with("/login"));
        let r = c
            .post("/b/free/write", &[("title", "t"), ("content", "<p>c</p>")])
            .await;
        assert!(r.location().unwrap().starts_with("/login"));
        assert_eq!(last_post_id(&pool).await, 0);

        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        assert_eq!(c.get("/b/free/write").await.status, 200);
        // 운영자 전용 게시판은 일반 회원 403
        assert_eq!(c.get("/b/notice/write").await.status, 403);
        let r = c
            .post(
                "/b/notice/write",
                &[("title", "t"), ("content", "<p>c</p>")],
            )
            .await;
        assert_eq!(r.status, 403);
        assert_eq!(last_post_id(&pool).await, 0);
    })
    .await;
}

#[tokio::test]
async fn forms_contain_csrf_and_post_without_token_is_rejected() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free", "member").await;
        let uid = add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let r = c.get("/b/free/write").await;
        assert!(
            r.body.contains(r#"name="_csrf_token""#),
            "글쓰기 폼 CSRF 누락"
        );
        c.post(
            "/b/free/write",
            &[("title", "제목"), ("content", "<p>본문</p>"), ("tags", "")],
        )
        .await;
        let id = last_post_id(&pool).await;
        assert!(id > 0);
        crate::framework::dialect::query("UPDATE posts SET user_id = ? WHERE id = ?")
            .bind(uid)
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        let r = c.get(&format!("/b/free/{id}/edit")).await;
        assert!(
            r.body.contains(r#"name="_csrf_token""#),
            "수정 폼 CSRF 누락"
        );
        // 상세의 삭제 폼도 CSRF 포함
        let r = c.get(&format!("/b/free/{id}")).await;
        assert!(r.body.contains(&format!("/b/free/{id}/delete")));
        assert!(r.body.contains(r#"name="_csrf_token""#));
    })
    .await;
}

#[tokio::test]
async fn create_sanitizes_html_and_computes_summary_and_tags() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free", "member").await;
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let evil = r#"<p onclick="x()">안녕 <b>세상</b></p><script>alert(1)</script><img src="/x.png" onerror="alert(2)"><a href="javascript:alert(3)">링크</a>"#;
        let r = c
            .post(
                "/b/free/write?q=rust&field=tag&page=3",
                &[("title", " 첫 글 "), ("content", evil), ("tags", " Rust, 러스트 ,Rust")],
            )
            .await;
        // 작성 후: 1페이지(검색 유지)
        assert_eq!(r.location(), Some("/b/free?q=rust&field=tag"));
        let id = last_post_id(&pool).await;
        let (title, content, summary) = post_row(&pool, id).await.unwrap();
        assert_eq!(title, "첫 글");
        for bad in ["<script", "onclick", "onerror", "javascript:", "alert"] {
            assert!(!content.contains(bad), "{bad}: {content}");
        }
        assert_eq!(summary, "안녕 세상 링크");
        assert_eq!(tags_of(&pool, id).await, vec!["Rust", "러스트"]);
    })
    .await;
}

#[tokio::test]
async fn invalid_input_is_rejected_without_saving() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free", "member").await;
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let eleven = (1..=11)
            .map(|i| format!("t{i}"))
            .collect::<Vec<_>>()
            .join(",");
        let long_tag = "가".repeat(21);
        let cases: Vec<(&str, &str, String)> = vec![
            ("", "<p>c</p>", String::new()),
            ("t", "<p> </p><script>x</script>", String::new()),
            ("t", "<p>c</p>", eleven),
            ("t", "<p>c</p>", long_tag),
            ("t", "<p>c</p>", "a<b".to_string()),
        ];
        for (title, content, tags) in cases {
            let r = c
                .post(
                    "/b/free/write",
                    &[("title", title), ("content", content), ("tags", &tags)],
                )
                .await;
            assert_eq!(r.status, 200, "폼 재표시: {title}/{tags}");
            assert!(
                r.body.contains("alert-error") || r.body.contains("form-error"),
                "오류 메시지 없음"
            );
            assert_eq!(
                last_post_id(&pool).await,
                0,
                "저장되면 안 됨: {title}/{tags}"
            );
        }
    })
    .await;
}

#[tokio::test]
async fn edit_and_delete_only_author_or_admin() {
    with_app(|mut c, pool| async move {
        let bid = add_board(&pool, "free", "member").await;
        let author = add_user(&pool, "a@test.dev", "active").await;
        add_user(&pool, "b@test.dev", "active").await;
        let admin = add_user(&pool, "admin@test.dev", "active").await;
        make_admin(&pool, admin).await;
        let id = crate::framework::dialect::insert_id("INSERT INTO posts (board_id, user_id, title, content, summary) VALUES (?, ?, '원제', '<p>원문</p>', '원문')")
            .bind(bid).bind(author).fetch(&pool).await.unwrap() as i64;

        // 타인(b) → 403, 변경 없음
        login(&mut c, "b@test.dev").await;
        assert_eq!(c.get(&format!("/b/free/{id}/edit")).await.status, 403);
        let r = c.post(&format!("/b/free/{id}/edit"), &[("title", "해킹"), ("content", "<p>x</p>"), ("tags", "")]).await;
        assert_eq!(r.status, 403);
        let r = c.post(&format!("/b/free/{id}/delete"), &[]).await;
        assert_eq!(r.status, 403);
        assert_eq!(post_row(&pool, id).await.unwrap().0, "원제");

        // 비회원 → 로그인으로
        let mut g = c.fresh();
        let r = g.post(&format!("/b/free/{id}/delete"), &[]).await;
        assert!(r.location().unwrap().starts_with("/login"));
        assert!(post_row(&pool, id).await.is_some());

        // 운영자 → 수정·삭제 허용
        let mut a = c.fresh();
        login(&mut a, "admin@test.dev").await;
        let r = a.post(&format!("/b/free/{id}/edit?page=2"), &[("title", "운영자수정"), ("content", "<p>새글</p>"), ("tags", "x")]).await;
        // 수정 후: 수정한 글 상세로 이동(목록 쿼리 유지)
        assert_eq!(r.location(), Some(format!("/b/free/{id}?page=2").as_str()));
        assert_eq!(post_row(&pool, id).await.unwrap().0, "운영자수정");
        let r = a.post(&format!("/b/free/{id}/delete?q=a&page=2"), &[]).await;
        assert_eq!(r.location(), Some("/b/free?q=a&page=2"));
        // 삭제는 휴지통 이동(이슈 #121): 행은 남는다
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM posts WHERE id = ? AND deleted_at IS NOT NULL")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 1);
    })
    .await;
}

#[tokio::test]
async fn author_can_edit_and_tags_are_replaced() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free", "member").await;
        add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        c.post(
            "/b/free/write",
            &[("title", "t"), ("content", "<p>c</p>"), ("tags", "a,b,c")],
        )
        .await;
        let id = last_post_id(&pool).await;
        assert_eq!(tags_of(&pool, id).await, vec!["a", "b", "c"]);
        // 수정 폼에 기존 태그가 채워진다
        let r = c.get(&format!("/b/free/{id}/edit")).await;
        assert!(
            r.body.contains("a, b, c") || r.body.contains("a,b,c"),
            "{}",
            r.body
        );
        c.post(
            &format!("/b/free/{id}/edit"),
            &[
                ("title", "t2"),
                ("content", "<p>c2</p><script>x</script>"),
                ("tags", "b,d"),
            ],
        )
        .await;
        assert_eq!(tags_of(&pool, id).await, vec!["b", "d"]);
        let (title, content, _) = post_row(&pool, id).await.unwrap();
        assert_eq!((title.as_str(), content.contains("script")), ("t2", false));
        // 잘못된 수정은 기존 값을 유지
        c.post(
            &format!("/b/free/{id}/edit"),
            &[("title", ""), ("content", "<p>c3</p>"), ("tags", "z")],
        )
        .await;
        assert_eq!(post_row(&pool, id).await.unwrap().0, "t2");
        assert_eq!(tags_of(&pool, id).await, vec!["b", "d"]);
    })
    .await;
}

#[tokio::test]
async fn post_of_other_board_is_404_and_images_link_to_post() {
    with_app(|mut c, pool| async move {
        add_board(&pool, "free", "member").await;
        add_board(&pool, "other", "member").await;
        let uid = add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        let file = |user: i64, path: &'static str| {
            let pool = pool.clone();
            async move {
                crate::framework::dialect::insert_id("INSERT INTO files (user_id, kind, original_name, path, size) VALUES (?, 'image', 'a.png', ?, 1)")
                    .bind(user).bind(path).fetch(&pool).await.unwrap() as i64
            }
        };
        let mine = file(uid, "/public/uploads/board/img/mine.png").await;
        let other_user = add_user(&pool, "b@test.dev", "active").await;
        let theirs = file(other_user, "/public/uploads/board/img/theirs.png").await;
        let html = r#"<p><img src="/public/uploads/board/img/theirs.png"><img src="/public/uploads/board/img/mine.png"></p>"#;
        c.post("/b/free/write", &[("title", "t"), ("content", html), ("tags", "")]).await;
        let id = last_post_id(&pool).await;
        let (thumb,): (Option<i64>,) = crate::framework::dialect::query_as("SELECT thumbnail_file_id FROM posts WHERE id = ?").bind(id).fetch_one(&pool).await.unwrap();
        // 남의 파일은 연결·썸네일 대상이 아니다
        assert_eq!(thumb, Some(mine));
        let pid = |f: i64| { let pool = pool.clone(); async move { crate::framework::dialect::query_scalar::<Option<i64>>("SELECT post_id FROM files WHERE id = ?").bind(f).fetch_one(&pool).await.unwrap() } };
        assert_eq!(pid(mine).await, Some(id));
        assert_eq!(pid(theirs).await, None);
        // 다른 게시판 슬러그로는 접근 불가
        assert_eq!(c.get(&format!("/b/other/{id}/edit")).await.status, 404);
        assert_eq!(c.post(&format!("/b/other/{id}/delete"), &[]).await.status, 404);
        assert!(post_row(&pool, id).await.is_some());
    })
    .await;
}

// ---- 자동 저장 (이슈 #138) ----

const DRAFT_DONE: &str = "ainoto_draft_done";

#[tokio::test]
async fn write_forms_carry_a_draft_key_per_member_board_and_post() {
    with_app(|mut c, pool| async move {
        let free = add_board(&pool, "free", "member").await;
        let qna = add_board(&pool, "qna", "member").await;
        let a = add_user(&pool, "a@test.dev", "active").await;
        let b = add_user(&pool, "b@test.dev", "active").await;
        let mut other = c.fresh();
        login(&mut c, "a@test.dev").await;
        login(&mut other, "b@test.dev").await;
        let attr =
            |u: i64, board: i64, post: &str| format!(r#"data-draft-key="{u}.{board}.{post}""#);
        let r = c.get("/b/free/write").await;
        assert!(r.body.contains(&attr(a, free, "new")), "{}", r.body);
        assert!(r.body.contains("/public/js/post-draft.js"));
        assert!(c
            .get("/b/qna/write")
            .await
            .body
            .contains(&attr(a, qna, "new")));
        assert!(other
            .get("/b/free/write")
            .await
            .body
            .contains(&attr(b, free, "new")));
        c.post("/b/free/write", &[("title", "t"), ("content", "<p>c</p>")])
            .await;
        let id = last_post_id(&pool).await;
        let r = c.get(&format!("/b/free/{id}/edit")).await;
        assert!(r.body.contains(&attr(a, free, &id.to_string())));
    })
    .await;
}

#[tokio::test]
async fn draft_is_released_only_after_a_successful_save() {
    with_app(|mut c, pool| async move {
        let free = add_board(&pool, "free", "member").await;
        let a = add_user(&pool, "a@test.dev", "active").await;
        login(&mut c, "a@test.dev").await;
        // 검증 오류로 돌아오면 저장본을 남긴다
        let bad = [("title", ""), ("content", "<p>c</p>")];
        let good = [("title", "t"), ("content", "<p>c</p>")];
        let r = c.post("/b/free/write", &bad).await;
        assert!(r.body.contains("form-error"));
        assert_eq!(c.cookie(DRAFT_DONE), None);
        c.post("/b/free/write", &good).await;
        assert_eq!(
            c.cookie(DRAFT_DONE),
            Some(format!("{a}.{free}.new").as_str())
        );

        let id = last_post_id(&pool).await;
        let edit = format!("/b/free/{id}/edit");
        c.post(&edit, &bad).await;
        assert_eq!(
            c.cookie(DRAFT_DONE),
            Some(format!("{a}.{free}.new").as_str())
        );
        c.post(&edit, &good).await;
        assert_eq!(
            c.cookie(DRAFT_DONE),
            Some(format!("{a}.{free}.{id}").as_str())
        );
    })
    .await;
}
