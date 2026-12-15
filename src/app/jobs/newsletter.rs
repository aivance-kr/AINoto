use crate::app::jobs::send_mail::SendMailJob;
use crate::app::models::{board::Board, post::Post};
use crate::app::services::{newsletter, seo};
use crate::framework::{core::AppState, db::Model, worker::Job};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

const PAGE: i64 = 200;

/// 새 공개 글 한 건을 확정 구독자 전원에게 알린다(이슈 #146). 구독자마다 `SendMailJob` 을 따로
/// 올려 SMTP 재시도가 구독자 단위로 격리된다. 페이로드는 `post_id` 뿐이고 실행 시점에 글을
/// 다시 읽어 공개 여부를 확인한다. at-least-once 이므로 큐 적재 중 죽으면 일부가 중복 수신할 수 있다.
#[derive(Debug, Serialize, Deserialize)]
pub struct NewsletterPostJob {
    pub post_id: i64,
}

#[async_trait]
impl Job for NewsletterPostJob {
    fn name() -> &'static str {
        "NewsletterPostJob"
    }

    async fn handle(&self, state: &AppState) -> Result<(), String> {
        let post = match Post::find(&state.db, self.post_id).await {
            Ok(Some(p)) => p,
            Ok(None) => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        let board = match Board::find(&state.db, post.board_id).await {
            Ok(Some(b)) => b,
            Ok(None) => return Ok(()),
            Err(e) => return Err(e.to_string()),
        };
        // 그 사이 비공개·삭제됐으면 보내지 않는다
        if !crate::app::jobs::index_now::is_public(&board, &post) || board.perm_list != "all" {
            return Ok(());
        }
        let (base, site) = (seo::site_base_url(), seo::site_name());
        let path = format!("/b/{}/{}", board.slug, post.id);
        let mut after = 0;
        loop {
            let page = newsletter::confirmed_after(&state.db, after, PAGE)
                .await
                .map_err(|e| e.to_string())?;
            let Some(last) = page.last() else { break };
            after = last.id;
            for s in &page {
                let (subject, body) =
                    newsletter::post_mail(&base, &site, &post.title, &path, &s.unsub_token);
                state
                    .queue
                    .dispatch(SendMailJob {
                        to: s.email.clone(),
                        subject,
                        body,
                    })
                    .await;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn payload_roundtrips_through_json() {
        let back: NewsletterPostJob = serde_json::from_str(
            &serde_json::to_string(&NewsletterPostJob { post_id: 4 }).unwrap(),
        )
        .unwrap();
        assert_eq!(back.post_id, 4);
        assert_eq!(NewsletterPostJob::name(), "NewsletterPostJob");
    }
}
