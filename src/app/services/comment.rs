//! 댓글 추가·삭제·휴지통 (이슈 #78·#121, TRD §6.6). `posts.comment_count`(활성 댓글 수)는 같은 트랜잭션에서 증감한다.

use crate::app::services::db_compat::for_update;
use crate::framework::db::DbPool;
use crate::framework::dialect::UTC_NOW;

/// 댓글 최대 길이(글자 수). 컬럼은 `VARCHAR(2000)`.
pub const MAX_LEN: usize = 2000;
/// 댓글 작성 제한: IP당
pub const COMMENT_IP_MAX: i64 = 20;
pub const COMMENT_IP_WINDOW_SECS: u64 = 3600;

/// 평문 댓글 검증. 앞뒤 공백을 제거한 값을 돌려준다.
pub fn validate(raw: &str) -> Result<String, &'static str> {
    let v = raw.trim();
    if v.is_empty() {
        return Err("댓글 내용을 입력해 주세요.");
    }
    if v.chars().count() > MAX_LEN {
        return Err("댓글은 2000자 이하로 입력해 주세요.");
    }
    Ok(v.to_string())
}

/// 댓글 저장. `approved` 면 `comment_count` +1, `pending` 이면 승인 때 올린다.
pub async fn add_comment(
    pool: &DbPool,
    post_id: i64,
    user_id: i64,
    content: &str,
    status: &str,
) -> Result<i64, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let id = crate::framework::dialect::insert_id(
        "INSERT INTO comments (post_id, user_id, content, status) VALUES (?, ?, ?, ?)",
    )
    .bind(post_id)
    .bind(user_id)
    .bind(content)
    .bind(status)
    .fetch(&mut *tx)
    .await? as i64;
    if status == "approved" {
        crate::framework::dialect::query(
            "UPDATE posts SET comment_count = comment_count + 1 WHERE id = ?",
        )
        .bind(post_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(id)
}

/// 승인 대기 댓글을 공개하고 `comment_count` +1. 실제로 바뀌었을 때만 증가한다.
pub async fn approve_comment(
    pool: &DbPool,
    post_id: i64,
    comment_id: i64,
) -> Result<bool, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let n = crate::framework::dialect::query(
        "UPDATE comments SET status = 'approved' \
         WHERE id = ? AND post_id = ? AND status = 'pending' AND deleted_at IS NULL",
    )
    .bind(comment_id)
    .bind(post_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 1 {
        crate::framework::dialect::query(
            "UPDATE posts SET comment_count = comment_count + 1 WHERE id = ?",
        )
        .bind(post_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(n == 1)
}

/// 댓글을 휴지통으로 보내고, 승인된 댓글이면 `comment_count` -1. 실제로 바뀌었을 때만 감소한다(중복 삭제 방어).
pub async fn trash_comment(
    pool: &DbPool,
    post_id: i64,
    comment_id: i64,
) -> Result<bool, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let n = crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE comments SET deleted_at = {UTC_NOW} \
         WHERE id = ? AND post_id = ? AND deleted_at IS NULL"
    )))
    .bind(comment_id)
    .bind(post_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 1 {
        crate::framework::dialect::query(
            "UPDATE posts SET comment_count = CASE WHEN comment_count > 0 THEN comment_count - 1 ELSE 0 END WHERE id = ? \
             AND EXISTS (SELECT 1 FROM comments WHERE id = ? AND status = 'approved')",
        )
        .bind(post_id)
        .bind(comment_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(n == 1)
}

/// 휴지통의 댓글을 되살리고, 승인된 댓글이면 `comment_count` +1. 실제로 바뀌었을 때만 증가한다.
pub async fn restore_comment(
    pool: &DbPool,
    post_id: i64,
    comment_id: i64,
) -> Result<bool, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let n = crate::framework::dialect::query(
        "UPDATE comments SET deleted_at = NULL \
         WHERE id = ? AND post_id = ? AND deleted_at IS NOT NULL",
    )
    .bind(comment_id)
    .bind(post_id)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if n == 1 {
        crate::framework::dialect::query(
            "UPDATE posts SET comment_count = comment_count + 1 WHERE id = ? \
             AND EXISTS (SELECT 1 FROM comments WHERE id = ? AND status = 'approved')",
        )
        .bind(post_id)
        .bind(comment_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(n == 1)
}

/// 휴지통 댓글 영구 삭제. `comment_count` 는 휴지통에 넣을 때 이미 줄였으므로 건드리지 않는다.
pub async fn purge_comment(pool: &DbPool, comment_id: i64) -> Result<bool, sqlx::Error> {
    let n = crate::framework::dialect::query(
        "DELETE FROM comments WHERE id = ? AND deleted_at IS NOT NULL",
    )
    .bind(comment_id)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// 댓글 즉시 영구 삭제(승인 거부에 쓴다). 승인되고 휴지통에 없던 댓글만 `comment_count` -1.
pub async fn delete_comment(
    pool: &DbPool,
    post_id: i64,
    comment_id: i64,
) -> Result<bool, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let counted: Option<bool> = crate::framework::dialect::query_scalar(concat!(
        "SELECT status = 'approved' AND deleted_at IS NULL FROM comments \
         WHERE id = ? AND post_id = ?",
        for_update!()
    ))
    .bind(comment_id)
    .bind(post_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(counted) = counted else {
        return Ok(false);
    };
    crate::framework::dialect::query("DELETE FROM comments WHERE id = ?")
        .bind(comment_id)
        .execute(&mut *tx)
        .await?;
    if counted {
        crate::framework::dialect::query(
            "UPDATE posts SET comment_count = CASE WHEN comment_count > 0 THEN comment_count - 1 ELSE 0 END WHERE id = ?",
        )
        .bind(post_id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rules() {
        assert!(validate("").is_err());
        assert!(validate(" \n\t ").is_err());
        assert_eq!(validate("  안녕 ").unwrap(), "안녕");
        assert!(validate(&"가".repeat(2000)).is_ok());
        assert!(validate(&"가".repeat(2001)).is_err());
    }
}
