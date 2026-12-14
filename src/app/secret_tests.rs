//! 비밀글 통합 테스트 (이슈 #120): 비회원·타 회원·작성자·운영자 × 비밀글.
//! DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::db::DbPool;

const PW: &str = "password123";
const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 1, 2, 3, 4];
const OUTSIDER: &str = "other@test.dev";
const ALLOWED: [&str; 2] = ["author@test.dev", "admin@test.dev"];

async fn as_user(base: &Client, email: &str) -> Client {
    let mut c = base.fresh();
    let r = c
        .post("/login", &[("email", email), ("password", PW)])
        .await;
    assert_eq!(r.location(), Some("/"), "로그인 실패");
    c
}

async fn add_board(pool: &DbPool, skin: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_write, skin) VALUES (?, '자유', 20, 'member', ?)",
    )
    .bind(skin)
    .bind(skin)
    .fetch(pool)
    .await
    .unwrap()
     as i64
}

/// `author@`·`other@`·`admin@` 계정을 만들고 작성자 id 를 돌려준다.
async fn add_users(pool: &DbPool) -> i64 {
    let author = add_user(pool, "author@test.dev", "active").await;
    add_user(pool, OUTSIDER, "active").await;
    let admin = add_user(pool, "admin@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(admin)
        .execute(pool)
        .await
        .unwrap();
    author
}

async fn add_secret(pool: &DbPool, board_id: i64, user_id: i64, notice: bool) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary, is_notice, is_secret) \
         VALUES (?, ?, '숨김제목', '<p>숨김본문</p>', '숨김요약', ?, TRUE)",
    )
    .bind(board_id)
    .bind(user_id)
    .bind(notice)
    .fetch(pool)
    .await
    .unwrap() as i64
}

fn leaks(body: &str) -> bool {
    ["숨김제목", "숨김본문", "숨김요약"]
        .iter()
        .any(|s| body.contains(s))
}

#[tokio::test]
async fn list_masks_secret_posts_in_both_skins() {
    with_app(|c, pool| async move {
        let author = add_users(&pool).await;
        for skin in ["list", "blog", "gallery", "faq"] {
            let board = add_board(&pool, skin).await;
            let id = add_secret(&pool, board, author, false).await;
            let url = format!("/b/{skin}");
            let link = format!("href=\"/b/{skin}/{id}\"");

            for mut v in [c.fresh(), as_user(&c, OUTSIDER).await] {
                let r = v.get(&url).await;
                assert!(r.body.contains("비밀글"), "{skin} 잠금 표시");
                assert!(!leaks(&r.body), "{skin} 노출");
                assert!(!r.body.contains(&link), "{skin} 상세 링크");
                assert!(r.body.contains("전체 1건"), "{skin} 행은 남는다");
            }
            for email in ALLOWED {
                let r = as_user(&c, email).await.get(&url).await;
                assert!(r.body.contains("숨김제목"), "{skin} {email}");
                assert!(r.body.contains(&link), "{skin} {email}");
                // FAQ 는 목록에 본문까지 싣는다. 열람 권한이 있는 작성자·운영자에게는 보여야 한다.
                assert_eq!(
                    r.body.contains("숨김본문"),
                    skin == "faq",
                    "{skin} {email} 본문"
                );
            }
        }
    })
    .await;
}

#[tokio::test]
async fn secret_notice_is_hidden_from_unauthorized() {
    with_app(|c, pool| async move {
        let author = add_users(&pool).await;
        for skin in ["list", "blog", "gallery", "faq"] {
            let board = add_board(&pool, skin).await;
            add_secret(&pool, board, author, true).await;
            let url = format!("/b/{skin}");
            for mut v in [c.fresh(), as_user(&c, OUTSIDER).await] {
                let r = v.get(&url).await;
                assert!(!leaks(&r.body), "{skin} 노출");
                assert!(!r.body.contains("data-notice"), "{skin} 비밀 공지");
            }
            for email in ALLOWED {
                let r = as_user(&c, email).await.get(&url).await;
                assert!(r.body.contains("data-notice"), "{skin} {email}");
                assert!(r.body.contains("숨김제목"), "{skin} {email}");
                assert_eq!(
                    r.body.contains("숨김본문"),
                    skin == "faq",
                    "{skin} {email} 본문"
                );
            }
        }
    })
    .await;
}

#[tokio::test]
async fn search_and_count_exclude_secret_posts() {
    with_app(|c, pool| async move {
        let author = add_users(&pool).await;
        let board = add_board(&pool, "list").await;
        let id = add_secret(&pool, board, author, false).await;
        crate::framework::dialect::query("INSERT INTO tags (id, name) VALUES (1, 'tg')")
            .execute(&pool)
            .await
            .unwrap();
        crate::framework::dialect::query("INSERT INTO post_tags (post_id, tag_id) VALUES (?, 1)")
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        // 검색어는 검색창에 다시 출력되므로 행 링크와 건수로 판정한다
        let queries = [
            "q=%EC%88%A8%EA%B9%80%EC%A0%9C%EB%AA%A9&field=title",
            "q=%EC%88%A8%EA%B9%80%EB%B3%B8%EB%AC%B8&field=content",
            "q=tg&field=tag",
            "q=tg",
        ];
        let link = format!("href=\"/b/list/{id}?");
        for query in queries {
            let url = format!("/b/list?{query}");
            for mut v in [c.fresh(), as_user(&c, OUTSIDER).await] {
                let r = v.get(&url).await;
                assert!(r.body.contains("검색 결과 0건"), "{query}");
                assert!(!r.body.contains(&link), "{query}");
            }
            for email in ALLOWED {
                let r = as_user(&c, email).await.get(&url).await;
                assert!(r.body.contains("검색 결과 1건"), "{email} {query}");
                assert!(r.body.contains(&link), "{email} {query}");
            }
        }
    })
    .await;
}

#[tokio::test]
async fn home_latest_posts_hides_secret_titles() {
    with_app(|c, pool| async move {
        let author = add_users(&pool).await;
        let board = add_board(&pool, "list").await;
        add_secret(&pool, board, author, false).await;
        // 최신글 플러그인은 마이그레이션이 켜진 상태로 넣어 둔다
        for mut v in [c.fresh(), as_user(&c, OUTSIDER).await] {
            assert!(!leaks(&v.get("/").await.body));
        }
        for email in ALLOWED {
            let r = as_user(&c, email).await.get("/").await;
            assert!(r.body.contains("숨김제목"), "{email}");
        }
    })
    .await;
}

#[tokio::test]
async fn detail_and_comments_are_denied_to_unauthorized() {
    with_app(|c, pool| async move {
        let author = add_users(&pool).await;
        let board = add_board(&pool, "list").await;
        let id = add_secret(&pool, board, author, false).await;
        let url = format!("/b/list/{id}");
        let comments = format!("{url}/comments");
        let count = || async {
            crate::framework::dialect::query_scalar::<i64>("SELECT COUNT(*) FROM comments")
                .fetch_one(&pool)
                .await
                .unwrap()
        };

        let mut guest = c.fresh();
        let r = guest.get(&url).await;
        assert_eq!(r.status, 303);
        assert!(r.location().unwrap().starts_with("/login?next="));
        assert!(!leaks(&r.body));
        guest.post(&comments, &[("content", "손님")]).await;

        let mut other = as_user(&c, OUTSIDER).await;
        let r = other.get(&url).await;
        assert_eq!(r.status, 403);
        assert!(!leaks(&r.body));
        let r = other.post(&comments, &[("content", "타인")]).await;
        assert_eq!(r.status, 403);
        assert_eq!(count().await, 0);
        let views: i32 =
            crate::framework::dialect::query_scalar("SELECT view_count FROM posts WHERE id = ?")
                .bind(id)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(views, 0, "거부된 열람은 조회수에 넣지 않는다");

        for email in ALLOWED {
            let mut v = as_user(&c, email).await;
            let r = v.get(&url).await;
            assert_eq!(r.status, 200, "{email}");
            assert!(r.body.contains("숨김본문"), "{email}");
            v.post(&comments, &[("content", "확인")]).await;
        }
        assert_eq!(count().await, 2);

        // 본인 댓글이라도 글을 열람할 수 없으면 삭제할 수 없다
        let cid = crate::framework::dialect::insert_id(
            "INSERT INTO comments (post_id, user_id, content) \
             SELECT ?, id, 'x' FROM users WHERE email = ?",
        )
        .bind(id)
        .bind(OUTSIDER)
        .fetch(&pool)
        .await
        .unwrap();
        let r = other.post(&format!("{comments}/{cid}/delete"), &[]).await;
        assert_eq!(r.status, 403);
        assert_eq!(count().await, 3);
    })
    .await;
}

#[tokio::test]
async fn images_and_files_of_secret_posts_are_denied() {
    with_app(|c, pool| async move {
        let author = add_users(&pool).await;
        let board = add_board(&pool, "list").await;
        let id = add_secret(&pool, board, author, false).await;

        let mut v = as_user(&c, "author@test.dev").await;
        let r = v
            .post_multipart(
                "/upload/image",
                &[("board", "list")],
                &[("file", "a.png", "image/png", PNG)],
                true,
            )
            .await;
        assert_eq!(r.status, 200, "{}", r.body);
        let (img, path): (i64, String) =
            crate::framework::dialect::query_as("SELECT id, path FROM files")
                .fetch_one(&pool)
                .await
                .unwrap();
        // 업로드한 이미지를 글에 연결한다(`/files/:id` 도 같은 판정을 쓴다)
        crate::framework::dialect::query("UPDATE files SET post_id = ? WHERE id = ?")
            .bind(id)
            .bind(img)
            .execute(&pool)
            .await
            .unwrap();

        for url in [format!("/img/{img}"), format!("/files/{img}")] {
            assert_eq!(c.fresh().get(&url).await.status, 303, "{url}");
            let r = as_user(&c, OUTSIDER).await.get(&url).await;
            assert_eq!(r.status, 403, "{url}");
            for email in ALLOWED {
                let r = as_user(&c, email).await.get(&url).await;
                assert_eq!(r.status, 200, "{email} {url}");
                assert_eq!(r.cache_control.as_deref(), Some("private, no-store"));
            }
        }
        if let Some(p) = crate::app::services::upload::disk_path(&path) {
            let _ = std::fs::remove_file(p);
        }
    })
    .await;
}

#[tokio::test]
async fn author_can_set_and_clear_secret() {
    with_app(|c, pool| async move {
        add_users(&pool).await;
        add_board(&pool, "list").await;
        let is_secret = || async {
            crate::framework::dialect::query_scalar::<bool>("SELECT is_secret FROM posts")
                .fetch_one(&pool)
                .await
                .unwrap()
        };
        let mut v = as_user(&c, "author@test.dev").await;
        assert!(v
            .get("/b/list/write")
            .await
            .body
            .contains(r#"name="is_secret""#));
        let form = [("title", "제목"), ("content", "<p>본문</p>")];
        let mut secret = form.to_vec();
        secret.push(("is_secret", "1"));
        v.post("/b/list/write", &secret).await;
        assert!(is_secret().await);

        let id: i64 = crate::framework::dialect::query_scalar("SELECT id FROM posts")
            .fetch_one(&pool)
            .await
            .unwrap();
        let edit = format!("/b/list/{id}/edit");
        let body = v.get(&edit).await.body;
        assert!(body.contains(r#"name="is_secret" value="1" checked"#));
        assert!(body.contains(r#"name="secret_field""#));
        // 비밀글 항목이 없는 폼(업로드 테마의 write.html)으로 수정하면 기존 값을 유지한다
        v.post(&edit, &form).await;
        assert!(is_secret().await);
        // 항목이 있는 폼에서 체크를 풀면 해제된다
        let mut unchecked = form.to_vec();
        unchecked.push(("secret_field", "1"));
        v.post(&edit, &unchecked).await;
        assert!(!is_secret().await);
    })
    .await;
}
