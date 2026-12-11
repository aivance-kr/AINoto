//! 글 수정 이력·복구 통합 테스트 (이슈 #133). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::app::services::post_write::{self, PostInput};
use crate::framework::db::DbPool;

const PW: &str = "password123";

async fn as_user(base: &Client, email: &str) -> Client {
    let mut c = base.fresh();
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
    c
}

/// 작성자·타 회원·운영자 계정과 게시판·글(작성자 소유)을 만든다. `(author_id, board_slug, post_id)`
async fn setup(pool: &DbPool) -> (i64, i64) {
    let author = add_user(pool, "author@test.dev", "active").await;
    add_user(pool, "other@test.dev", "active").await;
    let admin = add_user(pool, "admin@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(admin)
        .execute(pool)
        .await
        .unwrap();
    let board = crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_write) VALUES ('rev', '이력', 20, 'member')",
    )
    .fetch(pool)
    .await
    .unwrap() as i64;
    let post = crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary) \
         VALUES (?, ?, '처음제목', '<p>첫줄</p><p>둘째줄</p>', '요약')",
    )
    .bind(board)
    .bind(author)
    .fetch(pool)
    .await
    .unwrap() as i64;
    (author, post)
}

async fn revision_count(pool: &DbPool, post: i64) -> i64 {
    crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM post_revisions WHERE post_id = ?")
        .bind(post)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn first_revision(pool: &DbPool, post: i64) -> i64 {
    crate::framework::dialect::query_scalar("SELECT MIN(id) FROM post_revisions WHERE post_id = ?")
        .bind(post)
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn edit(c: &mut Client, post: i64, title: &str, content: &str, tags: &str) {
    let r = c
        .post(
            &format!("/b/rev/{post}/edit"),
            &[("title", title), ("content", content), ("tags", tags)],
        )
        .await;
    assert_eq!(r.status, 303, "수정 실패: {}", r.body);
}

#[tokio::test]
async fn edit_saves_previous_state_and_skips_noop() {
    with_app(|c, pool| async move {
        let (author, post) = setup(&pool).await;
        let mut a = as_user(&c, "author@test.dev").await;
        edit(
            &mut a,
            post,
            "바뀐제목",
            "<p>첫줄</p><p>셋째줄</p>",
            "러스트, 웹",
        )
        .await;
        assert_eq!(revision_count(&pool, post).await, 1);
        let (title, content, tags, uid): (String, String, String, i64) =
            crate::framework::dialect::query_as(
                "SELECT title, content, tags, user_id FROM post_revisions WHERE post_id = ?",
            )
            .bind(post)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(title, "처음제목");
        assert_eq!(content, "<p>첫줄</p><p>둘째줄</p>");
        assert_eq!(tags, "");
        assert_eq!(uid, author);

        // 같은 내용으로 다시 저장(태그 순서만 다름) → 이력 없음
        edit(
            &mut a,
            post,
            "바뀐제목",
            "<p>첫줄</p><p>셋째줄</p>",
            "웹, 러스트",
        )
        .await;
        assert_eq!(revision_count(&pool, post).await, 1);

        // 태그만 바뀌어도 이력이 생기고, 이 이력에는 직전 태그가 담긴다
        edit(&mut a, post, "바뀐제목", "<p>첫줄</p><p>셋째줄</p>", "웹").await;
        assert_eq!(revision_count(&pool, post).await, 2);
        let last: String = crate::framework::dialect::query_scalar(
            "SELECT tags FROM post_revisions WHERE post_id = ? ORDER BY id DESC LIMIT 1",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(last, "러스트, 웹");
    })
    .await;
}

#[tokio::test]
async fn keeps_only_latest_50_revisions() {
    with_app(|_c, pool| async move {
        let (author, post) = setup(&pool).await;
        for i in 1..=53 {
            let input =
                PostInput::build(&format!("제목{i}"), &format!("<p>본문{i}</p>"), vec![]).unwrap();
            post_write::update_post(&pool, post, author, author, &input)
                .await
                .unwrap();
        }
        assert_eq!(revision_count(&pool, post).await, 50);
        // 가장 오래된 3개(처음제목, 제목1, 제목2)가 지워지고 '제목2' 다음 것부터 남는다
        let oldest: String = crate::framework::dialect::query_scalar(
            "SELECT title FROM post_revisions WHERE post_id = ? ORDER BY id ASC LIMIT 1",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(oldest, "제목3");
        let newest: String = crate::framework::dialect::query_scalar(
            "SELECT title FROM post_revisions WHERE post_id = ? ORDER BY id DESC LIMIT 1",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(newest, "제목52");
    })
    .await;
}

#[tokio::test]
async fn only_author_and_admin_can_view_and_restore() {
    with_app(|c, pool| async move {
        let (_, post) = setup(&pool).await;
        let mut a = as_user(&c, "author@test.dev").await;
        edit(&mut a, post, "바뀐제목", "<p>첫줄</p><p>셋째줄</p>", "").await;
        let rid = first_revision(&pool, post).await;
        let list = format!("/b/rev/{post}/revisions");
        let one = format!("{list}/{rid}");
        let restore = format!("{one}/restore");

        // 비회원: 로그인 리다이렉트
        let mut guest = c.fresh();
        for url in [&list, &one] {
            let r = guest.get(url).await;
            assert_eq!(r.status, 303, "{url}");
            assert!(r.location().unwrap().starts_with("/login?next="), "{url}");
            assert!(!r.body.contains("처음제목"));
        }
        assert_eq!(guest.post(&restore, &[]).await.status, 303);

        // 타 회원: 403, 글은 그대로
        let mut other = as_user(&c, "other@test.dev").await;
        for url in [&list, &one] {
            let r = other.get(url).await;
            assert_eq!(r.status, 403, "{url}");
            assert!(!r.body.contains("처음제목"));
        }
        assert_eq!(other.post(&restore, &[]).await.status, 403);
        let t: String =
            crate::framework::dialect::query_scalar("SELECT title FROM posts WHERE id = ?")
                .bind(post)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(t, "바뀐제목");
        assert_eq!(revision_count(&pool, post).await, 1);

        // 작성자·운영자: 목록·비교 화면
        for email in ["author@test.dev", "admin@test.dev"] {
            let mut v = as_user(&c, email).await;
            let r = v.get(&list).await;
            assert_eq!(r.status, 200, "{email}");
            assert!(r.body.contains("처음제목"), "{email}");
            assert_eq!(v.get(&one).await.status, 200, "{email}");
        }
        // 상세 화면 링크는 편집 권한자에게만
        let show = format!("/b/rev/{post}");
        assert!(a.get(&show).await.body.contains("수정 이력"));
        assert!(!other.get(&show).await.body.contains("수정 이력"));
        assert!(!guest.get(&show).await.body.contains("수정 이력"));
    })
    .await;
}

#[tokio::test]
async fn revision_of_another_post_is_not_found() {
    with_app(|c, pool| async move {
        let (author, post) = setup(&pool).await;
        let board: i64 = crate::framework::dialect::query_scalar("SELECT board_id FROM posts WHERE id = ?")
            .bind(post)
            .fetch_one(&pool)
            .await
            .unwrap();
        let other_post = crate::framework::dialect::insert_id(
            "INSERT INTO posts (board_id, user_id, title, content, summary) VALUES (?, ?, '다른글', '<p>x</p>', 'x')",
        )
        .bind(board)
        .bind(author)
        .fetch(&pool)
        .await
        .unwrap() as i64;
        let mut a = as_user(&c, "author@test.dev").await;
        edit(&mut a, post, "바뀐제목", "<p>바뀜</p>", "").await;
        let rid = first_revision(&pool, post).await;
        // 내 다른 글 주소로 이 이력을 열거나 복구할 수 없다
        let r = a.get(&format!("/b/rev/{other_post}/revisions/{rid}")).await;
        assert_eq!(r.status, 404);
        let r = a
            .post(&format!("/b/rev/{other_post}/revisions/{rid}/restore"), &[])
            .await;
        assert_eq!(r.status, 404);
        let t: String = crate::framework::dialect::query_scalar("SELECT title FROM posts WHERE id = ?")
            .bind(other_post)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(t, "다른글");
    })
    .await;
}

#[tokio::test]
async fn restore_returns_old_state_and_keeps_current_as_revision() {
    with_app(|c, pool| async move {
        let (_, post) = setup(&pool).await;
        let mut a = as_user(&c, "author@test.dev").await;
        // 처음 상태에 태그를 붙여 두고 수정한다
        crate::framework::dialect::query("INSERT INTO tags (name) VALUES ('옛태그')")
            .execute(&pool)
            .await
            .unwrap();
        crate::framework::dialect::query(
            "INSERT INTO post_tags (post_id, tag_id) SELECT ?, id FROM tags WHERE name = '옛태그'",
        )
        .bind(post)
        .execute(&pool)
        .await
        .unwrap();
        edit(
            &mut a,
            post,
            "바뀐제목",
            "<p>첫줄</p><p>셋째줄</p>",
            "새태그",
        )
        .await;
        let rid = first_revision(&pool, post).await;

        let r = a
            .post(&format!("/b/rev/{post}/revisions/{rid}/restore"), &[])
            .await;
        assert_eq!(r.status, 303);
        assert_eq!(r.location(), Some(format!("/b/rev/{post}").as_str()));
        let page = a.get(&format!("/b/rev/{post}")).await;
        assert!(page.body.contains("이전 버전으로 복구했습니다."));
        assert!(page.body.contains("처음제목"));
        assert!(page.body.contains("둘째줄"));
        assert!(!page.body.contains("셋째줄"));
        let tags: Vec<String> = crate::framework::dialect::query_scalar(
            "SELECT t.name FROM post_tags pt JOIN tags t ON t.id = pt.tag_id WHERE pt.post_id = ?",
        )
        .bind(post)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(tags, vec!["옛태그"]);
        // 복구 직전(바뀐제목) 상태가 새 이력으로 남는다
        assert_eq!(revision_count(&pool, post).await, 2);
        let newest: String = crate::framework::dialect::query_scalar(
            "SELECT title FROM post_revisions WHERE post_id = ? ORDER BY id DESC LIMIT 1",
        )
        .bind(post)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(newest, "바뀐제목");

        // GET 으로는 복구되지 않는다
        let r = a
            .get(&format!("/b/rev/{post}/revisions/{rid}/restore"))
            .await;
        assert_ne!(r.status, 200);
    })
    .await;
}

#[tokio::test]
async fn admin_restore_brings_back_notice_flag() {
    with_app(|c, pool| async move {
        let (_, post) = setup(&pool).await;
        crate::framework::dialect::query("UPDATE posts SET is_notice = TRUE WHERE id = ?")
            .bind(post)
            .execute(&pool)
            .await
            .unwrap();
        let mut admin = as_user(&c, "admin@test.dev").await;
        // 운영자 폼은 공지 체크 해제로 수정 → 이력에는 공지 상태가 남는다
        edit(&mut admin, post, "바뀐제목", "<p>바뀜</p>", "").await;
        let notice: bool =
            crate::framework::dialect::query_scalar("SELECT is_notice FROM posts WHERE id = ?")
                .bind(post)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(!notice);
        let rid = first_revision(&pool, post).await;
        admin
            .post(&format!("/b/rev/{post}/revisions/{rid}/restore"), &[])
            .await;
        let notice: bool =
            crate::framework::dialect::query_scalar("SELECT is_notice FROM posts WHERE id = ?")
                .bind(post)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert!(notice);
    })
    .await;
}

#[tokio::test]
async fn compare_view_shows_changed_lines_only() {
    with_app(|c, pool| async move {
        let (_, post) = setup(&pool).await;
        let mut a = as_user(&c, "author@test.dev").await;
        edit(&mut a, post, "바뀐제목", "<p>첫줄</p><p>셋째줄</p>", "").await;
        let rid = first_revision(&pool, post).await;
        let r = a.get(&format!("/b/rev/{post}/revisions/{rid}")).await;
        assert_eq!(r.status, 200);
        assert!(
            r.body
                .contains(r#"<span class="diff-del">- &lt;p&gt;둘째줄&lt;/p&gt;"#),
            "{}",
            r.body
        );
        assert!(r
            .body
            .contains(r#"<span class="diff-add">+ &lt;p&gt;셋째줄&lt;/p&gt;"#));
        assert!(r.body.contains("처음제목") && r.body.contains("바뀐제목"));
    })
    .await;
}

#[tokio::test]
async fn deleting_post_removes_revisions() {
    with_app(|c, pool| async move {
        let (_, post) = setup(&pool).await;
        let mut a = as_user(&c, "author@test.dev").await;
        edit(&mut a, post, "바뀐제목", "<p>바뀜</p>", "").await;
        assert_eq!(revision_count(&pool, post).await, 1);
        post_write::delete_post(&pool, post).await.unwrap();
        assert_eq!(revision_count(&pool, post).await, 0);
    })
    .await;
}
