//! 운영자 휴지통: 삭제된 글·댓글 목록, 영구 삭제, 30일 자동 비움 (이슈 #121). HTTP 에 의존하지 않는다.
//! 복원은 `post_write::restore_post`·`comment::restore_comment` 가 맡는다.

use crate::app::services::board_search::seoul_datetime;
use crate::app::services::post_write;
use crate::framework::db::DbPool;
use crate::framework::dialect::interval;
use chrono::{DateTime, Utc};
use serde::Serialize;
use sqlx::FromRow;

/// 휴지통 보관 기간(일)
pub const KEEP_DAYS: u32 = 30;
/// 자동 비움 1회당 최대 건수(글·댓글 각각). 남은 것은 다음 회차에 지운다.
const PURGE_LIMIT: u32 = 100;
const EXCERPT_CHARS: usize = 60;

#[derive(FromRow)]
struct PostRow {
    id: i64,
    board_name: String,
    title: String,
    nickname: String,
    deleted_at: DateTime<Utc>,
}

#[derive(FromRow)]
struct CommentRow {
    id: i64,
    board_name: String,
    title: String,
    content: String,
    nickname: String,
    deleted_at: DateTime<Utc>,
}

/// 휴지통 목록 한 줄(글·댓글 공용). `excerpt` 는 댓글에만 있다.
#[derive(Debug, Serialize)]
pub struct TrashItem {
    pub id: i64,
    pub board_name: String,
    /// 글 제목(댓글이면 달린 글의 제목)
    pub title: String,
    pub excerpt: String,
    pub nickname: String,
    pub deleted_at: String,
}

fn deleted_label(t: DateTime<Utc>) -> String {
    seoul_datetime(t, "%Y-%m-%d %H:%M")
}

fn offset(page: u32, per_page: u32) -> u64 {
    u64::from(page.max(1) - 1) * u64::from(per_page)
}

/// 삭제된 글 한 페이지와 전체 건수. 최신 삭제 순.
pub async fn list_posts(
    pool: &DbPool,
    page: u32,
    per_page: u32,
) -> Result<(Vec<TrashItem>, i64), sqlx::Error> {
    let total: i64 = crate::framework::dialect::query_scalar(
        "SELECT COUNT(*) FROM posts WHERE deleted_at IS NOT NULL",
    )
    .fetch_one(pool)
    .await?;
    let rows: Vec<PostRow> = crate::framework::dialect::query_as(
        "SELECT p.id, b.name AS board_name, p.title, COALESCE(u.nickname, '') AS nickname, p.deleted_at \
         FROM posts p JOIN boards b ON b.id = p.board_id LEFT JOIN users u ON u.id = p.user_id \
         WHERE p.deleted_at IS NOT NULL ORDER BY p.deleted_at DESC, p.id DESC LIMIT ? OFFSET ?",
    )
    .bind(i64::from(per_page))
    .bind(offset(page, per_page) as i64)
    .fetch_all(pool)
    .await?;
    let items = rows
        .into_iter()
        .map(|r| TrashItem {
            id: r.id,
            board_name: r.board_name,
            title: r.title,
            excerpt: String::new(),
            nickname: r.nickname,
            deleted_at: deleted_label(r.deleted_at),
        })
        .collect();
    Ok((items, total))
}

/// 삭제된 댓글 한 페이지와 전체 건수. 최신 삭제 순. 휴지통에 있는 글의 댓글도 포함한다.
pub async fn list_comments(
    pool: &DbPool,
    page: u32,
    per_page: u32,
) -> Result<(Vec<TrashItem>, i64), sqlx::Error> {
    let total: i64 = crate::framework::dialect::query_scalar(
        "SELECT COUNT(*) FROM comments WHERE deleted_at IS NOT NULL",
    )
    .fetch_one(pool)
    .await?;
    let rows: Vec<CommentRow> = crate::framework::dialect::query_as(
        "SELECT c.id, b.name AS board_name, p.title, c.content, COALESCE(u.nickname, '') AS nickname, c.deleted_at \
         FROM comments c JOIN posts p ON p.id = c.post_id JOIN boards b ON b.id = p.board_id \
         LEFT JOIN users u ON u.id = c.user_id \
         WHERE c.deleted_at IS NOT NULL ORDER BY c.deleted_at DESC, c.id DESC LIMIT ? OFFSET ?",
    )
    .bind(i64::from(per_page))
    .bind(offset(page, per_page) as i64)
    .fetch_all(pool)
    .await?;
    let items = rows
        .into_iter()
        .map(|r| TrashItem {
            id: r.id,
            board_name: r.board_name,
            title: r.title,
            excerpt: r.content.chars().take(EXCERPT_CHARS).collect(),
            nickname: r.nickname,
            deleted_at: deleted_label(r.deleted_at),
        })
        .collect();
    Ok((items, total))
}

/// 휴지통의 글만 영구 삭제한다(활성 글은 건드리지 않는다). 지웠으면 true.
pub async fn purge_post(pool: &DbPool, post_id: i64) -> Result<bool, sqlx::Error> {
    let trashed: Option<i64> = crate::framework::dialect::query_scalar(
        "SELECT id FROM posts WHERE id = ? AND deleted_at IS NOT NULL",
    )
    .bind(post_id)
    .fetch_optional(pool)
    .await?;
    if trashed.is_none() {
        return Ok(false);
    }
    post_write::delete_post(pool, post_id).await?;
    Ok(true)
}

/// 휴지통에서 `KEEP_DAYS` 가 지난 글·댓글을 영구 삭제한다. (지운 글 수, 지운 댓글 수)
/// 다시 실행해도 안전하다.
pub async fn purge_trash(pool: &DbPool) -> Result<(u64, u64), sqlx::Error> {
    let ids: Vec<i64> = crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM posts WHERE deleted_at < (NOW() - {iv0}) LIMIT ?",
        iv0 = interval("?", "DAY")
    )))
    .bind(i64::from(KEEP_DAYS))
    .bind(i64::from(PURGE_LIMIT))
    .fetch_all(pool)
    .await?;
    let mut posts = 0;
    for id in ids {
        post_write::delete_post(pool, id).await?;
        posts += 1;
    }
    // 댓글 수는 휴지통에 넣을 때 이미 줄였다
    let comments = crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM comments WHERE id IN (SELECT id FROM \
         (SELECT id FROM comments WHERE deleted_at < (NOW() - {iv0}) LIMIT ?) AS old)",
        iv0 = interval("?", "DAY")
    )))
    .bind(i64::from(KEEP_DAYS))
    .bind(i64::from(PURGE_LIMIT))
    .execute(pool)
    .await?
    .rows_affected();
    Ok((posts, comments))
}
