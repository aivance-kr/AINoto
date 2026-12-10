use crate::app::services::theme::apply_active;
use crate::framework::core::{AppSession, BoxedFilter, Filter};
use crate::framework::db::DbPool;
use async_trait::async_trait;
use axum::{extract::Request, response::Response};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 활성 테마를 DB 와 다시 맞추는 최소 간격(초). 다중 인스턴스에서 다른 인스턴스가 바꾼 테마를 따라가기 위함.
const SYNC_TTL_SECS: i64 = 5;

/// 마지막 동기화 시각(Unix 초). 0 이면 아직 동기화한 적 없음.
static LAST_SYNC: AtomicI64 = AtomicI64::new(0);

/// 마지막 동기화 후 TTL 이 지났으면 동기화해야 한다. 시계가 거꾸로 가도 한 번은 동기화한다.
fn should_sync(last: i64, now: i64) -> bool {
    now < last || now - last >= SYNC_TTL_SECS
}

/// 동기화 한 번이 요청을 붙잡아 둘 수 있는 최대 시간.
const SYNC_TIMEOUT: Duration = Duration::from_secs(2);

/// 부팅 시 동기화를 마친 직후 호출해, 첫 요청이 곧바로 다시 동기화하지 않게 한다.
pub fn mark_synced() {
    LAST_SYNC.store(chrono::Utc::now().timestamp(), Ordering::Relaxed);
}

/// TTL 이 지났고 CAS 에 이긴 한 호출자만 동기화를 맡는다(동시 요청이 중복 호출하지 않게).
/// 성공·실패와 무관하게 `last` 는 `now` 로 전진한다(실패 시 재시도 폭주 방지, 의도된 동작).
fn try_claim(last: &AtomicI64, now: i64) -> bool {
    let cur = last.load(Ordering::Relaxed);
    should_sync(cur, now)
        && last
            .compare_exchange(cur, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
}

/// 요청마다(최대 5초에 한 번) 활성 테마를 DB 에서 다시 읽어 오버레이에 반영하는 전역 필터.
/// 실패해도 요청을 막지 않고 경고만 남긴다.
pub struct ThemeSyncFilter {
    db: DbPool,
}

impl ThemeSyncFilter {
    /// `ThemeSyncFilter::with_db(app.db_handle())` 로 바인딩한다.
    pub fn with_db(db: DbPool) -> BoxedFilter {
        Arc::new(Self { db })
    }
}

#[async_trait]
impl Filter for ThemeSyncFilter {
    async fn before(&self, req: &mut Request, _session: &AppSession) -> Result<(), Response> {
        // 정적 파일 요청에서는 DB 를 건드리지 않는다
        if req.uri().path().starts_with("/public/") {
            return Ok(());
        }
        let now = chrono::Utc::now().timestamp();
        if try_claim(&LAST_SYNC, now) {
            match tokio::time::timeout(SYNC_TIMEOUT, apply_active(&self.db)).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::warn!(error = %e, "활성 테마 동기화 실패"),
                Err(_) => tracing::warn!("활성 테마 동기화 시간 초과"),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn 처음에는_동기화한다() {
        assert!(should_sync(0, 1_000_000));
    }

    #[test]
    fn ttl_안에서는_건너뛴다() {
        assert!(!should_sync(100, 100));
        assert!(!should_sync(100, 104));
    }

    #[test]
    fn ttl_경과하면_동기화한다() {
        assert!(should_sync(100, 105));
        assert!(should_sync(100, 200));
    }

    #[test]
    fn 시계가_거꾸로_가면_동기화한다() {
        assert!(should_sync(200, 100));
    }

    #[test]
    fn try_claim_은_ttl_안에서_한_번만_성공한다() {
        let last = AtomicI64::new(0);
        assert!(try_claim(&last, 1_000));
        assert!(!try_claim(&last, 1_000));
        assert!(!try_claim(&last, 1_004));
        assert!(try_claim(&last, 1_005));
        assert_eq!(last.load(Ordering::Relaxed), 1_005);
    }
}
