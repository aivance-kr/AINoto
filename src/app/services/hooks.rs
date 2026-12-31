//! 이벤트 훅 (이슈 #149). 글·댓글·가입 이벤트를 한 곳에서 발행하고 등록된 핸들러에 나눠 준다.
//!
//! - 호출은 DB 트랜잭션 **커밋 후**에 한다(롤백된 동작이 이벤트로 나가지 않게).
//! - 핸들러 실패는 경고 로그만 남기고 다음 핸들러로 넘어간다. 본 요청은 막지 않는다.
//! - 핸들러는 컴파일 타임 정적 목록(`HANDLERS`)이다. 새 핸들러는 함수를 만들어 목록에 추가한다.

use crate::app::services::webhook;
use crate::framework::core::AppState;
use std::future::Future;
use std::pin::Pin;

/// 발행된 이벤트. `data` 에는 본문·비밀번호·토큰 같은 민감 정보를 넣지 않는다.
pub struct Event {
    pub name: &'static str,
    pub summary: String,
    pub data: serde_json::Value,
}

pub type HandlerFuture<'a> = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'a>>;
/// 핸들러 함수 모양. `C` 는 실제로는 `AppState` 이고, 테스트에서 가짜 컨텍스트를 쓰려고 제네릭으로 둔다.
pub type Handler<C> = for<'a> fn(&'a C, &'a Event) -> HandlerFuture<'a>;

/// 등록된 핸들러. 웹훅 전송(#142)이 첫 번째 핸들러다.
pub const HANDLERS: &[Handler<AppState>] = &[webhook_handler];

fn webhook_handler<'a>(state: &'a AppState, ev: &'a Event) -> HandlerFuture<'a> {
    Box::pin(async move {
        webhook::notify(state, ev.name, &ev.summary, ev.data.clone()).await;
        Ok(())
    })
}

/// 이벤트를 발행한다. 요청이 없는 크론에서도 쓰도록 `AppState` 를 받는다. 실패해도 호출자에게 에러를 돌려주지 않는다.
pub async fn emit(state: &AppState, name: &'static str, summary: &str, data: serde_json::Value) {
    let ev = Event {
        name,
        summary: summary.to_string(),
        data,
    };
    run(state, HANDLERS, &ev).await;
}

/// 주어진 핸들러를 순서대로 실행하고 성공한 개수를 돌려준다. 실패는 경고 로그만 남긴다.
pub async fn run<C>(ctx: &C, handlers: &[Handler<C>], ev: &Event) -> usize {
    let mut ok = 0;
    for h in handlers {
        match h(ctx, ev).await {
            Ok(()) => ok += 1,
            Err(e) => tracing::warn!(error = %e, event = ev.name, "이벤트 훅 핸들러 실패"),
        }
    }
    ok
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn event() -> Event {
        Event {
            name: "post.created",
            summary: "제목".into(),
            data: serde_json::json!({ "id": 1 }),
        }
    }

    fn counting<'a>(c: &'a AtomicUsize, _: &'a Event) -> HandlerFuture<'a> {
        Box::pin(async move {
            c.fetch_add(1, Ordering::SeqCst);
            Ok(())
        })
    }

    fn failing<'a>(c: &'a AtomicUsize, _: &'a Event) -> HandlerFuture<'a> {
        Box::pin(async move {
            c.fetch_add(10, Ordering::SeqCst);
            Err("실패".to_string())
        })
    }

    #[tokio::test]
    async fn failing_handler_does_not_stop_the_next_one() {
        let hits = AtomicUsize::new(0);
        let ok = run(&hits, &[failing, counting, counting], &event()).await;
        assert_eq!(ok, 2, "성공 수");
        assert_eq!(
            hits.load(Ordering::SeqCst),
            12,
            "모든 핸들러가 한 번씩 실행"
        );
    }

    #[tokio::test]
    async fn no_handlers_is_a_noop() {
        let hits = AtomicUsize::new(0);
        assert_eq!(run(&hits, &[], &event()).await, 0);
        assert_eq!(hits.load(Ordering::SeqCst), 0);
    }
}
