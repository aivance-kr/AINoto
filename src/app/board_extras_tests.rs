//! 인기글·관련 글·월별 아카이브·태그 페이지 통합 테스트 (이슈 #137). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::{add_user, with_app};
use crate::app::services::board_search;
use crate::framework::db::DbPool;
use axum::http::StatusCode;

async fn board(pool: &DbPool, slug: &str, perm_read: &str, skin: &str) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO boards (slug, name, per_page, perm_read, perm_write, skin) VALUES (?, ?, 20, ?, 'member', ?)",
    )
    .bind(slug)
    .bind(slug)
    .bind(perm_read)
    .bind(skin)
    .fetch(pool)
    .await
    .unwrap() as i64
}

/// 글 하나. `extra` 는 `is_secret`/`published_at` 같은 추가 SQL 조각 대신 개별 인자로 받는다.
async fn post(
    pool: &DbPool,
    bid: i64,
    uid: i64,
    title: &str,
    views: i32,
    likes: i32,
    created_at: &str,
) -> i64 {
    crate::framework::dialect::insert_id(
        "INSERT INTO posts (board_id, user_id, title, content, summary, view_count, like_count, created_at) \
         VALUES (?, ?, ?, '<p>본문</p>', '요약', ?, ?, ?)",
    )
    .bind(bid)
    .bind(uid)
    .bind(title)
    .bind(views)
    .bind(likes)
    .bind(
        crate::app::services::db_compat::db_time(
            chrono::NaiveDateTime::parse_from_str(created_at, "%Y-%m-%d %H:%M:%S")
                .unwrap()
                .and_utc(),
        ),
    )
    .fetch(pool)
    .await
    .unwrap() as i64
}

async fn tag(pool: &DbPool, pid: i64, name: &str) {
    let _ = crate::framework::dialect::query(sqlx::AssertSqlSafe(
        crate::framework::dialect::insert_ignore("tags", "name", "?"),
    ))
    .bind(name)
    .execute(pool)
    .await
    .unwrap();
    let tid: i64 = crate::framework::dialect::query_scalar("SELECT id FROM tags WHERE name = ?")
        .bind(name)
        .fetch_one(pool)
        .await
        .unwrap();
    crate::framework::dialect::query("INSERT INTO post_tags (post_id, tag_id) VALUES (?, ?)")
        .bind(pid)
        .bind(tid)
        .execute(pool)
        .await
        .unwrap();
}

async fn flag(pool: &DbPool, pid: i64, sql: &str) {
    crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE posts SET {sql} WHERE id = ?"
    )))
    .bind(pid)
    .execute(pool)
    .await
    .unwrap();
}

fn pos(body: &str, needle: &str) -> usize {
    body.find(needle)
        .unwrap_or_else(|| panic!("{needle} 없음: {body}"))
}

#[test]
fn parse_ym_accepts_only_yyyy_mm() {
    assert_eq!(board_search::parse_ym("2026-12"), Some((2026, 12)));
    assert_eq!(board_search::parse_ym("2026-01"), Some((2026, 1)));
    for bad in [
        "2026-13",
        "2026-00",
        "202612",
        "2026-1",
        "26-12",
        "2026/12",
        "2026-1a",
        "",
        "2026-12-01",
        "+026-12",
        "２０２６-12",
    ] {
        assert_eq!(board_search::parse_ym(bad), None, "{bad}");
    }
}

#[tokio::test]
async fn popular_orders_by_weighted_score_and_hides_non_public() {
    with_app(|c, pool| async move {
        let bid = board(&pool, "free", "all", "list").await;
        let uid = add_user(&pool, "a@test.dev", "active").await;
        let low = post(&pool, bid, uid, "낮은글", 5, 0, "2026-12-01 00:00:00").await;
        let _ = low;
        // 공감 3개(=30) + 조회 10 = 40 > 조회 35
        post(&pool, bid, uid, "공감많은글", 10, 3, "2026-12-02 00:00:00").await;
        post(&pool, bid, uid, "조회많은글", 35, 0, "2026-12-03 00:00:00").await;
        let secret = post(&pool, bid, uid, "비밀인기글", 999, 0, "2026-12-04 00:00:00").await;
        flag(&pool, secret, "is_secret = TRUE").await;
        let sched = post(&pool, bid, uid, "예약인기글", 999, 0, "2026-12-04 00:00:00").await;
        flag(&pool, sched, "published_at = '2036-01-01 00:00:00'").await;
        let trashed = post(&pool, bid, uid, "삭제인기글", 999, 0, "2026-12-04 00:00:00").await;
        flag(&pool, trashed, "deleted_at = '2026-12-05 00:00:00'").await;

        let mut c = c;
        let r = c.get("/b/free/popular").await;
        assert_eq!(r.status, StatusCode::OK);
        let (a, b, l) = (
            pos(&r.body, "공감많은글"),
            pos(&r.body, "조회많은글"),
            pos(&r.body, "낮은글"),
        );
        assert!(a < b && b < l, "가중치 순서");
        for hidden in ["비밀인기글", "예약인기글", "삭제인기글"] {
            assert!(!r.body.contains(hidden), "{hidden} 노출");
        }
    })
    .await;
}

#[tokio::test]
async fn popular_keeps_top_ten_and_blog_skin_renders_cards() {
    with_app(|mut c, pool| async move {
        let bid = board(&pool, "blog", "all", "blog").await;
        let uid = add_user(&pool, "a@test.dev", "active").await;
        for i in 1..=12 {
            post(
                &pool,
                bid,
                uid,
                &format!("글{i:02}번"),
                i,
                0,
                "2026-12-01 00:00:00",
            )
            .await;
        }
        let r = c.get("/b/blog/popular").await;
        assert!(r.body.contains("post-card"));
        assert!(r.body.contains("글12번") && r.body.contains("글03번"));
        assert!(!r.body.contains("글02번") && !r.body.contains("글01번"));
    })
    .await;
}

#[tokio::test]
async fn popular_is_cached_and_forgotten_on_like() {
    with_app(|c, pool| async move {
        let bid = board(&pool, "free", "all", "list").await;
        let author = add_user(&pool, "a@test.dev", "active").await;
        let p1 = post(&pool, bid, author, "첫글", 5, 0, "2026-12-01 00:00:00").await;
        let p2 = post(&pool, bid, author, "둘째글", 1, 0, "2026-12-02 00:00:00").await;
        let mut guest = c.fresh();
        let r = guest.get("/b/free/popular").await;
        assert!(pos(&r.body, "첫글") < pos(&r.body, "둘째글"));

        // 캐시 때문에 DB 변경이 바로 보이지 않는다
        flag(&pool, p2, "view_count = 500").await;
        let r = guest.get("/b/free/popular").await;
        assert!(pos(&r.body, "첫글") < pos(&r.body, "둘째글"), "캐시 적중");

        // 공감 토글이 캐시를 비워 바로 반영된다
        let mut member = c.fresh();
        let r = member
            .post(
                "/login",
                &[("email", "a@test.dev"), ("password", "password123")],
            )
            .await;
        assert_eq!(r.location(), Some("/"));
        member.post(&format!("/b/free/{p1}/like"), &[]).await;
        let r = guest.get("/b/free/popular").await;
        assert!(
            pos(&r.body, "둘째글") < pos(&r.body, "첫글"),
            "무효화 뒤 재계산"
        );
    })
    .await;
}

#[tokio::test]
async fn private_board_blocks_popular_archive_and_tags() {
    with_app(|mut c, pool| async move {
        let bid = board(&pool, "vip", "member", "list").await;
        let uid = add_user(&pool, "a@test.dev", "active").await;
        let pid = post(&pool, bid, uid, "비공개글", 1, 0, "2026-12-01 00:00:00").await;
        tag(&pool, pid, "러스트").await;
        for url in ["/b/vip/popular", "/b/vip/archive/2026-12", "/b/vip/tags"] {
            let r = c.get(url).await;
            assert!(r.status.is_redirection(), "{url} {:?}", r.status);
            assert!(!r.body.contains("비공개글"));
        }
    })
    .await;
}

#[tokio::test]
async fn related_posts_by_shared_tags() {
    with_app(|mut c, pool| async move {
        let bid = board(&pool, "free", "all", "list").await;
        let other = board(&pool, "other", "all", "list").await;
        let uid = add_user(&pool, "a@test.dev", "active").await;
        let cur = post(&pool, bid, uid, "현재글", 0, 0, "2026-12-01 00:00:00").await;
        let two = post(&pool, bid, uid, "태그둘공유", 0, 0, "2026-12-02 00:00:00").await;
        let one_new = post(&pool, bid, uid, "태그하나최신", 0, 0, "2026-12-03 00:00:00").await;
        let none = post(&pool, bid, uid, "태그없음", 0, 0, "2026-12-04 00:00:00").await;
        let secret = post(&pool, bid, uid, "비밀관련", 0, 0, "2026-12-05 00:00:00").await;
        let foreign = post(&pool, other, uid, "다른게시판", 0, 0, "2026-12-06 00:00:00").await;
        let _ = none;
        for t in ["가", "나"] {
            tag(&pool, cur, t).await;
            tag(&pool, two, t).await;
        }
        tag(&pool, cur, "다").await;
        tag(&pool, one_new, "다").await;
        tag(&pool, secret, "가").await;
        flag(&pool, secret, "is_secret = TRUE").await;
        tag(&pool, foreign, "가").await;

        let r = c.get(&format!("/b/free/{cur}")).await;
        let (a, b) = (pos(&r.body, "태그둘공유"), pos(&r.body, "태그하나최신"));
        assert!(a < b, "공유 태그 많은 순");
        assert!(r.body.contains("관련 글"));
        for hidden in ["비밀관련", "다른게시판", "태그없음"] {
            assert!(!r.body.contains(hidden), "{hidden}");
        }
        // 자기 자신은 관련 글 섹션에 나오지 않는다
        let section = &r.body[pos(&r.body, r#"id="related""#)..];
        assert!(!section.contains("현재글"));

        // 태그 없는 글에는 섹션이 없다
        let r = c.get(&format!("/b/free/{none}")).await;
        assert!(!r.body.contains("관련 글"));
    })
    .await;
}

#[tokio::test]
async fn archive_shows_only_that_month_and_rejects_bad_ym() {
    with_app(|mut c, pool| async move {
        let bid = board(&pool, "free", "all", "list").await;
        let uid = add_user(&pool, "a@test.dev", "active").await;
        post(&pool, bid, uid, "십이월글", 0, 0, "2026-12-10 00:00:00").await;
        post(&pool, bid, uid, "십일월글", 0, 0, "2026-11-10 00:00:00").await;
        // UTC 11-30 16:00 = 서울 12-01 01:00 → 12월
        post(
            &pool,
            bid,
            uid,
            "서울십이월첫날",
            0,
            0,
            "2026-11-30 16:00:00",
        )
        .await;
        // UTC 12-31 16:00 = 서울 01-01 01:00 → 다음 해 1월
        post(&pool, bid, uid, "서울새해글", 0, 0, "2026-12-31 16:00:00").await;

        let r = c.get("/b/free/archive/2026-12").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains("십이월글") && r.body.contains("서울십이월첫날"));
        assert!(!r.body.contains("십일월글") && !r.body.contains("서울새해글"));
        // 월 목록은 최신순
        let r = c.get("/b/free/archive/2026-11").await;
        assert!(r.body.contains("십일월글") && !r.body.contains("십이월글"));
        assert!(r.body.contains("/b/free/archive/2026-12"));

        for bad in ["2026-13", "202612", "2026-00", "abcd-ef"] {
            let r = c.get(&format!("/b/free/archive/{bad}")).await;
            assert_eq!(r.status, StatusCode::NOT_FOUND, "{bad}");
        }
        let r = c.get("/b/free/archive/2026-01").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(r.body.contains("이 달에 게시글이 없습니다"));
    })
    .await;
}

#[tokio::test]
async fn archive_months_listed_newest_first_on_board_index() {
    with_app(|mut c, pool| async move {
        let bid = board(&pool, "free", "all", "list").await;
        let uid = add_user(&pool, "a@test.dev", "active").await;
        post(&pool, bid, uid, "가", 0, 0, "2026-10-10 00:00:00").await;
        post(&pool, bid, uid, "나", 0, 0, "2026-12-10 00:00:00").await;
        post(&pool, bid, uid, "다", 0, 0, "2026-12-11 00:00:00").await;
        let months = board_search::months_for_test(&pool, bid).await;
        let yms: Vec<_> = months.iter().map(|m| (m.ym.as_str(), m.count)).collect();
        assert_eq!(yms, [("2026-12", 2), ("2026-10", 1)]);
        let r = c.get("/b/free").await;
        assert!(pos(&r.body, "archive/2026-12") < pos(&r.body, "archive/2026-10"));
        assert!(r.body.contains("/b/free/popular") && r.body.contains("/b/free/tags"));
    })
    .await;
}

#[tokio::test]
async fn tags_page_counts_public_posts_and_links_to_tag_search() {
    with_app(|mut c, pool| async move {
        let bid = board(&pool, "free", "all", "list").await;
        let uid = add_user(&pool, "a@test.dev", "active").await;
        let p1 = post(&pool, bid, uid, "하나", 0, 0, "2026-12-01 00:00:00").await;
        let p2 = post(&pool, bid, uid, "둘", 0, 0, "2026-12-02 00:00:00").await;
        let p3 = post(&pool, bid, uid, "셋비밀", 0, 0, "2026-12-03 00:00:00").await;
        flag(&pool, p3, "is_secret = TRUE").await;
        for p in [p1, p2, p3] {
            tag(&pool, p, "러스트").await;
        }
        tag(&pool, p1, "php").await;
        tag(&pool, p3, "비밀전용").await;
        let r = c.get("/b/free/tags").await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(
            r.body.contains("#러스트</a> <span class=\"muted\">(2)"),
            "{}",
            r.body
        );
        assert!(r.body.contains("#php</a> <span class=\"muted\">(1)"));
        assert!(!r.body.contains("비밀전용"));
        assert!(pos(&r.body, "러스트") < pos(&r.body, "php"));
        assert!(r.body.contains("field=tag"));
    })
    .await;
}
