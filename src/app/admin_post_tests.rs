//! 운영자 전체 게시물 통합 조회·강제 삭제 통합 테스트 (이슈 #126).
//! DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
use crate::framework::db::DbPool;
use axum::http::StatusCode;

const PW: &str = "password123";
const ADMIN: &str = "admin@test.dev";
const MEMBER: &str = "member@test.dev";

async fn add_board(pool: &DbPool, slug: &str, name: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page) VALUES (?, ?, 20)",
    )
    .bind(slug)
    .bind(name)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn add_post(pool: &DbPool, board: i64, user: i64, title: &str, secret: bool) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary, is_secret) \
         VALUES (?, ?, ?, '<p>본문</p>', '본문', ?)",
    )
    .bind(board)
    .bind(user)
    .bind(title)
    .bind(secret)
    .fetch(pool)
    .await
    .unwrap() as i64
}

/// 운영자·일반 회원을 만들고 (운영자 id, 회원 id) 를 돌려준다. 닉네임은 각각 `관리자`, `홍길동`.
async fn users(pool: &DbPool) -> (i64, i64) {
    let admin = add_user(pool, ADMIN, "active").await;
    let member = add_user(pool, MEMBER, "active").await;
    for (id, nick, role) in [(admin, "관리자", "admin"), (member, "홍길동", "member")] {
        crate::framework::dialect::query("UPDATE users SET nickname = ?, role = ? WHERE id = ?")
            .bind(nick)
            .bind(role)
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
    }
    (admin, member)
}

async fn login(base: &Client, email: &str, admin: bool) -> Client {
    let mut c = base.fresh();
    let (path, to) = if admin {
        ("/admin/login", "/admin")
    } else {
        ("/login", "/")
    };
    let r = c.post(path, &[("email", email), ("password", PW)]).await;
    assert_eq!(r.location(), Some(to), "로그인 실패");
    c
}

#[tokio::test]
async fn admin_sees_posts_of_all_boards_in_one_screen() {
    with_app(|c, pool| async move {
        let (admin, member) = users(&pool).await;
        let a = add_board(&pool, "free", "자유게시판").await;
        let b = add_board(&pool, "qna", "질문게시판").await;
        add_post(&pool, a, member, "자유글하나", false).await;
        add_post(&pool, b, member, "질문글하나", false).await;
        add_post(&pool, a, admin, "운영자글", false).await;
        let mut ad = login(&c, ADMIN, true).await;

        let r = ad.get("/admin/posts").await;
        assert_eq!(r.status, StatusCode::OK);
        for t in ["자유글하나", "질문글하나", "운영자글", "총 3건"] {
            assert!(r.body.contains(t), "{t}");
        }

        // 게시판 필터
        let r = ad.get(&format!("/admin/posts?board={b}")).await;
        assert!(r.body.contains("질문글하나") && !r.body.contains("자유글하나"));
        assert!(r.body.contains("총 1건"));
        // 제목 검색, 작성자 검색
        let r = ad
            .get("/admin/posts?q=%EC%9A%B4%EC%98%81%EC%9E%90%EA%B8%80&field=title")
            .await;
        assert!(r.body.contains("운영자글") && !r.body.contains("자유글하나"));
        let r = ad
            .get("/admin/posts?q=%ED%99%8D%EA%B8%B8%EB%8F%99&field=author")
            .await;
        assert!(r.body.contains("자유글하나") && r.body.contains("질문글하나"));
        assert!(!r.body.contains("운영자글"));
        // 게시판 필터 + 검색 조합
        let r = ad
            .get(&format!(
                "/admin/posts?board={a}&q=%ED%99%8D%EA%B8%B8%EB%8F%99&field=author"
            ))
            .await;
        assert!(r.body.contains("자유글하나") && !r.body.contains("질문글하나"));
    })
    .await;
}

#[tokio::test]
async fn pagination_is_twenty_per_page_and_keeps_filters() {
    with_app(|c, pool| async move {
        let (_, member) = users(&pool).await;
        let a = add_board(&pool, "free", "자유게시판").await;
        for i in 1..=25 {
            add_post(&pool, a, member, &format!("페이징글{i:02}번"), false).await;
        }
        let mut ad = login(&c, ADMIN, true).await;
        let r = ad
            .get(&format!(
                "/admin/posts?board={a}&q=%ED%8E%98%EC%9D%B4%EC%A7%95"
            ))
            .await;
        assert!(r.body.contains("총 25건"));
        assert!(r.body.contains("페이징글25번") && r.body.contains("페이징글06번"));
        assert!(!r.body.contains("페이징글05번"));
        // 페이지 링크가 게시판·검색어를 유지한다
        assert!(
            r.body.contains(&format!(
                "board={a}&amp;q=%ED%8E%98%EC%9D%B4%EC%A7%95&amp;page=2"
            )) || r
                .body
                .contains(&format!("board={a}&q=%ED%8E%98%EC%9D%B4%EC%A7%95&page=2")),
            "{}",
            r.body
        );
        let r = ad
            .get(&format!(
                "/admin/posts?board={a}&q=%ED%8E%98%EC%9D%B4%EC%A7%95&page=2"
            ))
            .await;
        assert!(r.body.contains("페이징글05번") && r.body.contains("페이징글01번"));
        assert!(!r.body.contains("페이징글06번"));
    })
    .await;
}

#[tokio::test]
async fn secret_post_is_listed_for_admin_with_badge() {
    with_app(|c, pool| async move {
        let (_, member) = users(&pool).await;
        let a = add_board(&pool, "free", "자유게시판").await;
        add_post(&pool, a, member, "비밀제목", true).await;
        let mut ad = login(&c, ADMIN, true).await;
        let r = ad.get("/admin/posts").await;
        // 운영자는 비밀글을 모두 열람하므로 제목이 보이고, 비밀 표시가 붙는다(#120 정책: 운영자 열람 허용)
        assert!(r.body.contains("비밀제목"));
        assert!(r.body.contains("비밀</span>"));
    })
    .await;
}

#[tokio::test]
async fn admin_delete_moves_post_to_trash_and_hides_it_from_list() {
    with_app(|c, pool| async move {
        let (_, member) = users(&pool).await;
        let a = add_board(&pool, "free", "자유게시판").await;
        let keep = add_post(&pool, a, member, "남는글", false).await;
        let gone = add_post(&pool, a, member, "지울글", false).await;
        let mut ad = login(&c, ADMIN, true).await;

        let r = ad
            .post(&format!("/admin/posts/{gone}/delete?board={a}"), &[])
            .await;
        assert_eq!(
            r.location(),
            Some(format!("/admin/posts?board={a}").as_str())
        );
        let r = ad.get(&format!("/admin/posts?board={a}")).await;
        assert!(r.body.contains("남는글") && !r.body.contains("지울글"));
        // 하드 삭제가 아니라 휴지통 이동이다 (#121)
        let n: i64 = crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM posts WHERE id = {gone} AND deleted_at IS NOT NULL"
        )))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1);
        assert!(ad.get("/admin/trash").await.body.contains("지울글"));
        // 없는 글·이미 휴지통인 글
        assert_eq!(
            ad.post("/admin/posts/999999/delete", &[]).await.status,
            StatusCode::NOT_FOUND
        );
        let r = ad.post(&format!("/admin/posts/{gone}/delete"), &[]).await;
        assert_eq!(r.location(), Some("/admin/posts"));
        let _ = keep;
    })
    .await;
}

#[tokio::test]
async fn guests_and_members_are_sent_to_admin_login() {
    with_app(|c, pool| async move {
        let (_, member) = users(&pool).await;
        let a = add_board(&pool, "free", "자유게시판").await;
        let id = add_post(&pool, a, member, "보호글", false).await;
        let mut m = login(&c, MEMBER, false).await;
        let mut g = c.fresh();
        for cl in [&mut g, &mut m] {
            let r = cl.get("/admin/posts").await;
            assert_eq!(r.location(), Some("/admin/login"));
            let r = cl.post(&format!("/admin/posts/{id}/delete"), &[]).await;
            assert_eq!(r.location(), Some("/admin/login"));
        }
        let n: i64 = crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT COUNT(*) FROM posts WHERE id = {id} AND deleted_at IS NULL"
        )))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 1, "직접 POST 로 삭제되면 안 된다");
    })
    .await;
}
