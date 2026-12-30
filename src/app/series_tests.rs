//! 시리즈(연재) 통합 테스트 (이슈 #138). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app, Client};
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

async fn add_board(pool: &DbPool, slug: &str, perm_read: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_read, perm_write) VALUES (?, ?, 20, ?, 'member')",
    )
    .bind(slug)
    .bind(slug)
    .bind(perm_read)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn add_post(pool: &DbPool, board: i64, user: i64, title: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary) VALUES (?, ?, ?, '<p>본문</p>', '요약')",
    )
    .bind(board)
    .bind(user)
    .bind(title)
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn add_series(pool: &DbPool, user: i64, title: &str) -> i64 {
    crate::framework::dialect::insert_id("INSERT INTO series (user_id, title) VALUES (?, ?)")
        .bind(user)
        .bind(title)
        .fetch(pool)
        .await
        .unwrap() as i64
}

async fn link(pool: &DbPool, series: i64, post: i64, position: i32) {
    crate::framework::dialect::query(
        "INSERT INTO series_posts (series_id, post_id, position) VALUES (?, ?, ?)",
    )
    .bind(series)
    .bind(post)
    .bind(position)
    .execute(pool)
    .await
    .unwrap();
}

async fn admin(pool: &DbPool) -> i64 {
    let id = add_user(pool, "admin@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    id
}

fn pos(body: &str, needle: &str) -> usize {
    body.find(needle)
        .unwrap_or_else(|| panic!("'{needle}' 없음: {body}"))
}

#[tokio::test]
async fn series_detail_orders_by_position_and_post_nav_links_neighbors() {
    with_app(|c, pool| async move {
        let b = add_board(&pool, "free", "all").await;
        let u = add_user(&pool, "a@test.dev", "active").await;
        let s = add_series(&pool, u, "연재물").await;
        let p1 = add_post(&pool, b, u, "첫글").await;
        let p2 = add_post(&pool, b, u, "둘째글").await;
        let p3 = add_post(&pool, b, u, "셋째글").await;
        // 글 id 순서와 다르게 둔다
        link(&pool, s, p3, 1).await;
        link(&pool, s, p1, 2).await;
        link(&pool, s, p2, 3).await;

        let mut g = c.fresh();
        let body = g.get(&format!("/series/{s}")).await.body;
        assert!(pos(&body, "셋째글") < pos(&body, "첫글"));
        assert!(pos(&body, "첫글") < pos(&body, "둘째글"));
        assert!(g.get("/series").await.body.contains("글 3개"));

        let body = g.get(&format!("/b/free/{p1}")).await.body;
        assert!(body.contains("series-nav"));
        assert!(body.contains(&format!("/b/free/{p3}")), "이전 글 링크");
        assert!(body.contains(&format!("/b/free/{p2}")), "다음 글 링크");
        // 첫 글은 이전 글이 없다
        let body = g.get(&format!("/b/free/{p3}")).await.body;
        assert!(body.contains("이전 글 없음"));
        // 시리즈에 없는 글에는 내비가 없다
        let lone = add_post(&pool, b, u, "혼자").await;
        assert!(!g
            .get(&format!("/b/free/{lone}"))
            .await
            .body
            .contains("series-nav"));
    })
    .await;
}

#[tokio::test]
async fn hidden_posts_are_excluded_from_list_count_and_nav() {
    with_app(|c, pool| async move {
        let open = add_board(&pool, "free", "all").await;
        let members = add_board(&pool, "closed", "member").await;
        let u = add_user(&pool, "a@test.dev", "active").await;
        add_user(&pool, "b@test.dev", "active").await;
        let s = add_series(&pool, u, "혼합").await;
        let p1 = add_post(&pool, open, u, "공개1").await;
        let secret = add_post(&pool, open, u, "비밀글제목").await;
        let sched = add_post(&pool, open, u, "예약글제목").await;
        let priv_post = add_post(&pool, members, u, "회원게시판글").await;
        let p5 = add_post(&pool, open, u, "공개2").await;
        for (i, p) in [p1, secret, sched, priv_post, p5].into_iter().enumerate() {
            link(&pool, s, p, i as i32 + 1).await;
        }
        crate::framework::dialect::query("UPDATE posts SET is_secret = TRUE WHERE id = ?")
            .bind(secret)
            .execute(&pool)
            .await
            .unwrap();
        crate::framework::dialect::query("UPDATE posts SET published_at = ? WHERE id = ?")
            .bind(crate::app::services::db_compat::db_time(
                chrono::Utc::now() + chrono::Duration::hours(2),
            ))
            .bind(sched)
            .execute(&pool)
            .await
            .unwrap();

        let mut g = c.fresh();
        let body = g.get(&format!("/series/{s}")).await.body;
        for hidden in ["비밀글제목", "예약글제목", "회원게시판글"] {
            assert!(!body.contains(hidden), "비회원에게 {hidden} 노출");
        }
        assert!(body.contains("공개1") && body.contains("공개2"));
        assert!(g.get("/series").await.body.contains("글 2개"));
        // 내비: 공개1 의 다음은 숨은 글을 건너뛴 공개2
        let body = g.get(&format!("/b/free/{p1}")).await.body;
        assert!(body.contains(&format!("/b/free/{p5}")));
        for hidden in ["비밀글제목", "예약글제목", "회원게시판글"] {
            assert!(!body.contains(hidden), "내비에 {hidden} 노출");
        }

        // 다른 회원: 회원 게시판 글은 보이고, 남의 비밀글·예약 글은 여전히 숨는다
        let mut b = as_user(&c, "b@test.dev").await;
        let body = b.get(&format!("/series/{s}")).await.body;
        assert!(body.contains("회원게시판글"));
        assert!(!body.contains("비밀글제목") && !body.contains("예약글제목"));
        assert!(b.get("/series").await.body.contains("글 3개"));

        // 작성자: 자기 비밀글은 보인다
        let mut a = as_user(&c, "a@test.dev").await;
        assert!(a
            .get(&format!("/series/{s}"))
            .await
            .body
            .contains("비밀글제목"));
    })
    .await;
}

#[tokio::test]
async fn only_owner_or_admin_can_edit_and_delete() {
    with_app(|c, pool| async move {
        let b = add_board(&pool, "free", "all").await;
        let owner = add_user(&pool, "a@test.dev", "active").await;
        add_user(&pool, "b@test.dev", "active").await;
        admin(&pool).await;
        let s = add_series(&pool, owner, "원제").await;
        let p = add_post(&pool, b, owner, "글").await;
        link(&pool, s, p, 1).await;

        let url = format!("/series/{s}");
        let del = format!("/series/{s}/delete");
        // 비회원 → 로그인
        let mut g = c.fresh();
        assert!(g
            .post(&url, &[("title", "x")])
            .await
            .location()
            .unwrap()
            .starts_with("/login"));
        assert!(g
            .post(&del, &[])
            .await
            .location()
            .unwrap()
            .starts_with("/login"));
        // 타 회원 → 403
        let mut other = as_user(&c, "b@test.dev").await;
        assert_eq!(other.get(&format!("{url}/edit")).await.status, 403);
        assert_eq!(other.post(&url, &[("title", "해킹")]).await.status, 403);
        assert_eq!(other.post(&del, &[]).await.status, 403);
        let title: String = crate::framework::dialect::query_scalar("SELECT title FROM series")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(title, "원제");

        // 소유자·운영자는 수정 가능
        let mut o = as_user(&c, "a@test.dev").await;
        assert_eq!(o.get(&format!("{url}/edit")).await.status, 200);
        assert_eq!(
            o.post(&url, &[("title", "새제목"), ("description", "설명")])
                .await
                .location(),
            Some(url.as_str())
        );
        assert!(o.get(&url).await.body.contains("새제목"));
        let mut a = as_user(&c, "admin@test.dev").await;
        a.post(&url, &[("title", "운영자수정")]).await;
        assert!(a.get(&url).await.body.contains("운영자수정"));
        // 검증 실패는 저장하지 않는다
        let r = o.post(&url, &[("title", "  ")]).await;
        assert_eq!(r.status, 200);
        assert!(r.body.contains("제목은 1~200자"));

        // 삭제: 소속만 지워지고 글은 남는다
        assert_eq!(o.post(&del, &[]).await.location(), Some("/series"));
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM series_posts")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
        assert_eq!(g.get(&format!("/b/free/{p}")).await.status, 200);
        assert_eq!(g.get(&url).await.status, 404);
    })
    .await;
}

#[tokio::test]
async fn create_requires_member_and_validates() {
    with_app(|c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        let mut g = c.fresh();
        assert!(g
            .post("/series", &[("title", "t")])
            .await
            .location()
            .unwrap()
            .starts_with("/login"));
        let mut a = as_user(&c, "a@test.dev").await;
        let r = a.post("/series", &[("title", "")]).await;
        assert_eq!(r.status, 200);
        let r = a
            .post(
                "/series",
                &[("title", "t"), ("description", &"가".repeat(256))],
            )
            .await;
        assert!(r.body.contains("설명은 255자"));
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM series")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
        let r = a
            .post("/series", &[("title", "  연재  "), ("description", "d")])
            .await;
        assert!(r.location().unwrap().starts_with("/series/"));
        let t: (i64, String) =
            crate::framework::dialect::query_as("SELECT user_id, title FROM series")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(t.1, "연재");
        assert!(g.get("/series").await.body.contains("연재"));
    })
    .await;
}

fn w<'a>(title: &'a str, keys: Vec<&'a str>) -> Vec<(&'a str, &'a str)> {
    let mut f = vec![
        ("title", title),
        ("content", "<p>본문</p>"),
        ("series_field", "1"),
    ];
    f.extend(keys.into_iter().map(|k| (k, "1")));
    f
}

#[tokio::test]
async fn write_form_links_post_to_many_series_with_separate_order() {
    with_app(|c, pool| async move {
        add_board(&pool, "free", "all").await;
        let u = add_user(&pool, "a@test.dev", "active").await;
        let other = add_user(&pool, "b@test.dev", "active").await;
        let s1 = add_series(&pool, u, "시리즈1").await;
        let s2 = add_series(&pool, u, "시리즈2").await;
        let foreign = add_series(&pool, other, "남의시리즈").await;
        let mut a = as_user(&c, "a@test.dev").await;

        // 폼에는 본인 시리즈만 나온다
        let form = a.get("/b/free/write").await.body;
        assert!(form.contains("시리즈1") && form.contains("시리즈2"));
        assert!(!form.contains("남의시리즈"));

        let k1 = format!("series_{s1}");
        let k2 = format!("series_{s2}");
        let kf = format!("series_{foreign}");
        // 첫 글: 시리즈1 만. 남의 시리즈 키를 섞어도 무시된다
        a.post("/b/free/write", &w("글A", vec![&k1, &kf])).await;
        // 둘째 글: 시리즈1·2 모두
        a.post("/b/free/write", &w("글B", vec![&k1, &k2])).await;
        let ids: Vec<(String, i64)> =
            crate::framework::dialect::query_as("SELECT title, id FROM posts ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        let (pa, pb) = (ids[0].1, ids[1].1);
        let rows: Vec<(i64, i64, i32)> = crate::framework::dialect::query_as(
            "SELECT series_id, post_id, position FROM series_posts ORDER BY series_id, position",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows, vec![(s1, pa, 1), (s1, pb, 2), (s2, pb, 1)]);

        // 수정: 글A 를 시리즈2 로 옮긴다. 시리즈1 의 글B 순서는 그대로
        let f = w("글A", vec![&k2]);
        a.post(&format!("/b/free/{pa}/edit"), &f).await;
        let rows: Vec<(i64, i64, i32)> = crate::framework::dialect::query_as(
            "SELECT series_id, post_id, position FROM series_posts ORDER BY series_id, position",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows, vec![(s1, pb, 2), (s2, pb, 1), (s2, pa, 2)]);

        // 수정 폼은 현재 소속을 체크해 보여 준다
        let form = a.get(&format!("/b/free/{pa}/edit")).await.body;
        assert!(form.contains(&format!(r#"name="series_{s2}" value="1" checked"#)));
        assert!(!form.contains(&format!(r#"name="series_{s1}" value="1" checked"#)));

        // series_field 가 없는 폼(업로드 테마)은 소속을 건드리지 않는다
        a.post(
            &format!("/b/free/{pb}/edit"),
            &[("title", "글B2"), ("content", "<p>본문</p>")],
        )
        .await;
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM series_posts")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 3);
        // 전부 해제
        a.post(
            &format!("/b/free/{pb}/edit"),
            &[
                ("title", "글B3"),
                ("content", "<p>본문</p>"),
                ("series_field", "1"),
            ],
        )
        .await;
        let n: i64 = crate::framework::dialect::query_scalar(
            "SELECT COUNT(*) FROM series_posts WHERE post_id = ?",
        )
        .bind(pb)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(n, 0);
    })
    .await;
}

#[tokio::test]
async fn admin_edit_keeps_memberships_in_series_it_cannot_pick_and_post_delete_cascades() {
    with_app(|c, pool| async move {
        let b = add_board(&pool, "free", "all").await;
        let owner = add_user(&pool, "a@test.dev", "active").await;
        add_user(&pool, "b@test.dev", "active").await;
        admin(&pool).await;
        let s = add_series(&pool, owner, "시리즈").await;
        let p = add_post(&pool, b, owner, "글").await;
        link(&pool, s, p, 1).await;

        // 소유자가 아닌 일반 회원(작성자 아님)은 글을 고칠 수 없다(403)
        let mut other = as_user(&c, "b@test.dev").await;
        let r = other
            .post(
                &format!("/b/free/{p}/edit"),
                &[
                    ("title", "x"),
                    ("content", "<p>c</p>"),
                    ("series_field", "1"),
                ],
            )
            .await;
        assert_eq!(r.status, 403);

        // 운영자가 시리즈 선택 없이(체크 해제) 저장하면 운영자는 전체를 관리하므로 소속이 풀린다
        let mut a = as_user(&c, "admin@test.dev").await;
        a.post(
            &format!("/b/free/{p}/edit"),
            &[
                ("title", "글"),
                ("content", "<p>c</p>"),
                ("series_field", "1"),
            ],
        )
        .await;
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM series_posts")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);

        // 글 영구 삭제 시 소속도 함께 지워진다
        link(&pool, s, p, 1).await;
        crate::app::services::post_write::delete_post(&pool, p)
            .await
            .unwrap();
        let n: i64 = crate::framework::dialect::query_scalar("SELECT COUNT(*) FROM series_posts")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(n, 0);
    })
    .await;
}

#[tokio::test]
async fn author_edit_keeps_membership_in_others_series() {
    with_app(|c, pool| async move {
        let b = add_board(&pool, "free", "all").await;
        let author = add_user(&pool, "a@test.dev", "active").await;
        let owner = add_user(&pool, "b@test.dev", "active").await;
        let s = add_series(&pool, owner, "남의시리즈").await;
        let own = add_series(&pool, author, "내시리즈").await;
        let p = add_post(&pool, b, author, "글").await;
        link(&pool, s, p, 1).await;
        let mut a = as_user(&c, "a@test.dev").await;
        a.post(
            &format!("/b/free/{p}/edit"),
            &[
                ("title", "글"),
                ("content", "<p>c</p>"),
                ("series_field", "1"),
                (&format!("series_{own}"), "1"),
            ],
        )
        .await;
        let rows: Vec<(i64,)> = crate::framework::dialect::query_as(
            "SELECT series_id FROM series_posts WHERE post_id = ? ORDER BY series_id",
        )
        .bind(p)
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(rows, vec![(s,), (own,)]);
    })
    .await;
}
