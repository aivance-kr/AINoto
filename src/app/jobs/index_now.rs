use crate::app::models::{board::Board, post::Post};
use crate::app::services::seo;
use crate::framework::{core::AppState, db::Model, worker::Job};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

const ENDPOINT: &str = "https://api.indexnow.org/indexnow";

/// IndexNow 키(운영자 사이트 설정, 없으면 `INDEXNOW_KEY`). 비었거나 프로토콜 규격(8~128자, 영숫자·`-`)에 맞지 않으면 `None`
/// → 제출하지 않는다. 키는 URL 경로에 쓰이므로 규격 밖의 값은 거른다.
pub fn key() -> Option<String> {
    let k = crate::app::services::site::option(crate::app::services::site::KEY_INDEXNOW)
        .unwrap_or_else(|| crate::framework::config::env("INDEXNOW_KEY", ""));
    let k = k.trim();
    valid_key(k).then(|| k.to_string())
}

pub fn valid_key(k: &str) -> bool {
    (8..=128).contains(&k.len()) && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// 비회원에게 공개된 글인가: 게시판 읽기 `all` + 비밀글·휴지통·예약 발행 전이 아님.
pub fn is_public(board: &Board, post: &Post) -> bool {
    board.perm_read == "all"
        && !post.is_secret
        && post.deleted_at.is_none()
        && crate::app::services::scheduled_publish::post_is_published(post)
}

/// `https://host` 형태의 절대 주소에서 호스트 부분(포트 포함)
fn host_of(base: &str) -> &str {
    base.split("://")
        .nth(1)
        .unwrap_or(base)
        .split('/')
        .next()
        .unwrap_or("")
}

fn payload(base: &str, key: &str, url: &str) -> serde_json::Value {
    serde_json::json!({
        "host": host_of(base),
        "key": key,
        "keyLocation": format!("{base}/{key}.txt"),
        "urlList": [url],
    })
}

/// 공개 글 발행·수정 시 IndexNow 에 URL 1건을 제출한다(이슈 #132).
/// 페이로드는 `post_id` 만 담고 실행 시점에 URL·공개 여부를 다시 계산하므로, 재시도·중복 실행돼도
/// 같은 URL 이 한 번 더 제출될 뿐이다(IndexNow 는 멱등).
#[derive(Debug, Serialize, Deserialize)]
pub struct IndexNowJob {
    pub post_id: i64,
}

#[async_trait]
impl Job for IndexNowJob {
    fn name() -> &'static str {
        "IndexNowJob"
    }

    async fn handle(&self, state: &AppState) -> Result<(), String> {
        let Some(key) = key() else { return Ok(()) };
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
        if !is_public(&board, &post) {
            return Ok(());
        }
        let base = seo::site_base_url();
        let url = format!("{base}/b/{}/{}", board.slug, post.id);
        let res = reqwest::Client::new()
            .post(ENDPOINT)
            .timeout(std::time::Duration::from_secs(10))
            .json(&payload(&base, &key, &url))
            .send()
            .await
            .map_err(|e| format!("IndexNow 요청 실패: {}", e.without_url()))?;
        if res.status().is_success() {
            Ok(())
        } else {
            Err(format!("IndexNow 응답 {}", res.status()))
        }
    }

    /// 외부 연동의 일시 장애를 견디도록 기본(2회)보다 1회 넉넉히 재시도한다.
    fn max_retries(&self) -> u32 {
        3
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    fn board(perm_read: &str) -> Board {
        Board {
            id: 1,
            slug: "free".into(),
            name: "자유".into(),
            description: None,
            skin: "list".into(),
            per_page: 20,
            perm_list: "all".into(),
            perm_read: perm_read.into(),
            perm_write: "member".into(),
            perm_comment: "member".into(),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    fn post(secret: bool, deleted: bool) -> Post {
        Post {
            id: 7,
            board_id: 1,
            user_id: 1,
            title: "t".into(),
            content: String::new(),
            summary: String::new(),
            meta_description: None,
            thumbnail_file_id: None,
            view_count: 0,
            comment_count: 0,
            like_count: 0,
            is_notice: false,
            is_secret: secret,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            published_at: None,
            deleted_at: deleted.then(Utc::now),
        }
    }

    #[test]
    fn payload_roundtrips_through_json() {
        let back: IndexNowJob =
            serde_json::from_str(&serde_json::to_string(&IndexNowJob { post_id: 9 }).unwrap())
                .unwrap();
        assert_eq!(back.post_id, 9);
        assert_eq!(IndexNowJob::name(), "IndexNowJob");
    }

    #[test]
    fn only_public_posts_are_submitted() {
        assert!(is_public(&board("all"), &post(false, false)));
        assert!(!is_public(&board("member"), &post(false, false)));
        assert!(!is_public(&board("admin"), &post(false, false)));
        assert!(!is_public(&board("all"), &post(true, false)));
        assert!(!is_public(&board("all"), &post(false, true)));
    }

    #[test]
    fn payload_has_host_key_location_and_single_url() {
        let p = payload(
            "https://ex.com:8443",
            "abcd1234",
            "https://ex.com:8443/b/f/7",
        );
        assert_eq!(p["host"], "ex.com:8443");
        assert_eq!(p["keyLocation"], "https://ex.com:8443/abcd1234.txt");
        assert_eq!(p["urlList"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn host_strips_scheme_and_path() {
        assert_eq!(host_of("http://127.0.0.1:3000"), "127.0.0.1:3000");
        assert_eq!(host_of("https://a.com/x"), "a.com");
    }
}
