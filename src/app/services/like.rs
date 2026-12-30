//! 공감(좋아요) 토글 (이슈 #136). `posts.like_count` 는 같은 트랜잭션에서 증감한다.

use crate::framework::db::DbPool;

/// 공감 토글. 공감됐으면 `true`, 취소됐으면 `false`.
/// 증가는 실제로 삽입됐을 때만, 감소는 실제로 지워졌을 때만 한다.
pub async fn toggle_like(pool: &DbPool, post_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let inserted = crate::framework::dialect::query(sqlx::AssertSqlSafe(
        crate::framework::dialect::insert_ignore("post_likes", "post_id, user_id", "?, ?"),
    ))
    .bind(post_id)
    .bind(user_id)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if inserted {
        crate::framework::dialect::query(
            "UPDATE posts SET like_count = like_count + 1 WHERE id = ?",
        )
        .bind(post_id)
        .execute(&mut *tx)
        .await?;
    } else {
        let deleted = crate::framework::dialect::query(
            "DELETE FROM post_likes WHERE post_id = ? AND user_id = ?",
        )
        .bind(post_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
            == 1;
        if deleted {
            crate::framework::dialect::query(
                "UPDATE posts SET like_count = CASE WHEN like_count > 0 THEN like_count - 1 ELSE 0 END WHERE id = ?",
            )
            .bind(post_id)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(inserted)
}

/// 이 회원이 이미 공감했는지
pub async fn liked_by(pool: &DbPool, post_id: i64, user_id: i64) -> Result<bool, sqlx::Error> {
    let n: i64 = crate::framework::dialect::query_scalar(
        "SELECT COUNT(*) FROM post_likes WHERE post_id = ? AND user_id = ?",
    )
    .bind(post_id)
    .bind(user_id)
    .fetch_one(pool)
    .await?;
    Ok(n > 0)
}
