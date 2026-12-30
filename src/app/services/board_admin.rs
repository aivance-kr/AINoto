//! 운영자 게시판 삭제 (이슈 #80).

use crate::framework::db::DbPool;

/// 삭제 확인 화면에 보여 줄 게시판별 연쇄 삭제 대상 건수.
#[derive(Debug, Default, serde::Serialize, sqlx::FromRow)]
pub struct BoardCounts {
    pub posts: i64,
    pub comments: i64,
    pub files: i64,
}

pub async fn counts(pool: &DbPool, board_id: i64) -> Result<BoardCounts, sqlx::Error> {
    crate::framework::dialect::query_as(
        "SELECT \
           (SELECT COUNT(*) FROM posts WHERE board_id = ? AND deleted_at IS NULL) AS posts, \
           (SELECT COUNT(*) FROM comments c JOIN posts p ON p.id = c.post_id WHERE p.board_id = ?) AS comments, \
           (SELECT COUNT(*) FROM files f JOIN posts p ON p.id = f.post_id WHERE p.board_id = ?) AS files",
    )
    .bind(board_id)
    .bind(board_id)
    .bind(board_id)
    .fetch_one(pool)
    .await
}

/// 게시판 삭제. `posts`·`comments`·`post_tags`·`post_views` 는 FK 캐스케이드,
/// `files` 는 FK 가 없어 행을 직접 지운다. 트랜잭션 커밋 뒤에 디스크 파일을 지운다
/// (실패해도 삭제는 유지, 남은 파일은 수동 정리 대상). 지운 게시판이 있었으면 true.
pub async fn delete_board(pool: &DbPool, board_id: i64) -> Result<bool, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    let paths: Vec<String> = crate::framework::dialect::query_scalar(
        "SELECT f.path FROM files f JOIN posts p ON p.id = f.post_id WHERE p.board_id = ?",
    )
    .bind(board_id)
    .fetch_all(&mut *tx)
    .await?;
    crate::framework::dialect::query(
        "DELETE FROM files WHERE post_id IN (SELECT id FROM posts WHERE board_id = ?)",
    )
    .bind(board_id)
    .execute(&mut *tx)
    .await?;
    let deleted = crate::framework::dialect::query("DELETE FROM boards WHERE id = ?")
        .bind(board_id)
        .execute(&mut *tx)
        .await?
        .rows_affected()
        > 0;
    tx.commit().await?;
    for p in paths {
        crate::app::services::upload::remove_disk(&p).await;
    }
    Ok(deleted)
}
