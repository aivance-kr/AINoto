//! 글 공개 이벤트(`post.created`·`post.updated`) 발행 (이슈 #142, #126).
//!
//! `post.created` 는 글이 처음 공개될 때 한 번만 보낸다. 등록 요청과 예약 발행 스캔이 같은 글을 볼 수 있어
//! `webhook_created_posts` 에 먼저 넣은 쪽만 보낸다(`newsletter_posts` 와 같은 방식).
//! 선점한 뒤 큐에 넣기 전에 프로세스가 죽으면 그 글은 보내지 않는다(중복보다 누락을 택한다).

use crate::app::jobs::index_now;
use crate::app::models::{board::Board, post::Post};
use crate::app::services::{hooks, scheduled_publish, seo, webhook};
use crate::framework::core::{AppError, AppState};
use crate::framework::db::{DbPool, Model};
use crate::framework::dialect;

/// `post.created` 를 보낼 권리를 선점한다. 이미 처리한 글이면 `false`.
async fn claim_created(pool: &DbPool, post_id: i64) -> Result<bool, sqlx::Error> {
    let res = dialect::query(sqlx::AssertSqlSafe(dialect::insert_ignore(
        "webhook_created_posts",
        "post_id",
        "?",
    )))
    .bind(post_id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// 페이로드에는 id·제목·URL·게시판만 담는다(본문 제외).
async fn emit(state: &AppState, board: &Board, post: &Post, event: &'static str) {
    let url = format!("{}/b/{}/{}", seo::site_base_url(), board.slug, post.id);
    hooks::emit(
        state,
        event,
        &post.title,
        serde_json::json!({ "id": post.id, "title": post.title, "url": url, "board": board.slug }),
    )
    .await;
}

/// 지금 공개된 글이면 돌려준다. 비공개 게시판·비밀글·예약 글은 `None`.
async fn find_public(state: &AppState, board: &Board, post_id: i64) -> Option<Post> {
    match Post::find(&state.db, post_id).await {
        Ok(post) => post.filter(|p| index_now::is_public(board, p)),
        Err(e) => {
            tracing::warn!(error = %e, post_id, "웹훅 대상 글 조회 실패");
            None
        }
    }
}

/// 공개 글이고 아직 보낸 적이 없으면 `post.created` 를 발행한다.
pub async fn created(state: &AppState, board: &Board, post_id: i64) {
    let Some(post) = find_public(state, board, post_id).await else {
        return;
    };
    match claim_created(&state.db, post_id).await {
        Ok(true) => emit(state, board, &post, webhook::POST_CREATED).await,
        Ok(false) => {}
        Err(e) => tracing::warn!(error = %e, post_id, "post.created 선점 실패"),
    }
}

/// 공개 글이면 `post.updated` 를 발행한다.
pub async fn updated(state: &AppState, board: &Board, post_id: i64) {
    if let Some(post) = find_public(state, board, post_id).await {
        emit(state, board, &post, webhook::POST_UPDATED).await;
    }
}

/// 예약 시각이 지난 글을 한 번씩 처리한다. 스캔 시각이 아니라 선점 표로 고르므로 재시작이나 긴 중단에도 빠지지 않는다.
/// 그 시점에 비공개인 글도 선점해, 나중에 게시판을 공개로 바꿀 때 지난 글이 새 글로 나가지 않게 한다.
pub async fn created_for_due(state: &AppState) -> Result<(), sqlx::Error> {
    let sql = format!(
        "SELECT p.id FROM posts p WHERE p.published_at IS NOT NULL AND {} \
         AND NOT EXISTS (SELECT 1 FROM webhook_created_posts w WHERE w.post_id = p.id) \
         ORDER BY p.id",
        scheduled_publish::published_cond("p")
    );
    let ids: Vec<i64> = dialect::query_scalar(sqlx::AssertSqlSafe(sql.as_str()))
        .fetch_all(&state.db)
        .await?;
    for id in ids {
        // 한 글의 조회 실패가 나머지를 막지 않는다. 선점하지 않았으므로 다음 회차에 다시 본다
        let (post, board) = match load(state, id).await {
            Ok(Some(found)) => found,
            Ok(None) => continue,
            Err(e) => {
                tracing::warn!(error = %e, post_id = id, "웹훅 대상 글 조회 실패");
                continue;
            }
        };
        if claim_created(&state.db, id).await? && index_now::is_public(&board, &post) {
            emit(state, &board, &post, webhook::POST_CREATED).await;
        }
    }
    Ok(())
}

async fn load(state: &AppState, post_id: i64) -> Result<Option<(Post, Board)>, AppError> {
    let Some(post) = Post::find(&state.db, post_id).await? else {
        return Ok(None);
    };
    let board = Board::find(&state.db, post.board_id).await?;
    Ok(board.map(|b| (post, b)))
}
