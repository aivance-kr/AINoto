use crate::app::services::{banner, site};
use crate::framework::core::{AppSession, BoxedFilter, Filter};
use crate::framework::db::DbPool;
use async_trait::async_trait;
use axum::{extract::Request, response::Response};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 사이트 설정을 DB 와 다시 맞추는 최소 간격(초). 다른 인스턴스가 바꾼 설정을 따라가기 위함.
const SYNC_TTL_SECS: i64 = 5;
const SYNC_TIMEOUT: Duration = Duration::from_secs(2);

/// 마지막 동기화 시각(Unix 초). 0 이면 아직 동기화한 적 없음.
static LAST_SYNC: AtomicI64 = AtomicI64::new(0);

fn should_sync(last: i64, now: i64) -> bool {
    now < last || now - last >= SYNC_TTL_SECS
}

/// 부팅 시 동기화를 마친 직후 호출해, 첫 요청이 곧바로 다시 동기화하지 않게 한다.
pub fn mark_synced() {
    LAST_SYNC.store(chrono::Utc::now().timestamp(), Ordering::Relaxed);
}

/// TTL 이 지났고 CAS 에 이긴 한 호출자만 동기화를 맡는다. 성공·실패와 무관하게 `last` 는 전진한다.
fn try_claim(last: &AtomicI64, now: i64) -> bool {
    let cur = last.load(Ordering::Relaxed);
    should_sync(cur, now)
        && last
            .compare_exchange(cur, now, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
}

/// 요청마다(최대 5초에 한 번) 사이트 설정·메뉴를 DB 에서 다시 읽어 전역 뷰 값에 반영하는 전역 필터.
/// 실패해도 요청을 막지 않고 경고만 남긴다(직전 값 유지).
pub struct SiteSyncFilter {
    db: DbPool,
}

impl SiteSyncFilter {
    pub fn with_db(db: DbPool) -> BoxedFilter {
        Arc::new(Self { db })
    }
}

#[async_trait]
impl Filter for SiteSyncFilter {
    async fn before(&self, req: &mut Request, _session: &AppSession) -> Result<(), Response> {
        if req.uri().path().starts_with("/public/") {
            return Ok(());
        }
        let now = chrono::Utc::now().timestamp();
        if try_claim(&LAST_SYNC, now) {
            let sync = async {
                site::refresh(&self.db).await?;
                banner::refresh(&self.db).await
            };
            match tokio::time::timeout(SYNC_TIMEOUT, sync).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::warn!(error = %e, "사이트 설정 동기화 실패"),
                Err(_) => tracing::warn!("사이트 설정 동기화 시간 초과"),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn syncs_first_time_and_after_ttl_only() {
        assert!(should_sync(0, 1_000_000));
        assert!(!should_sync(100, 104));
        assert!(should_sync(100, 105));
        assert!(should_sync(200, 100));
    }

    #[test]
    fn try_claim_succeeds_once_per_ttl() {
        let last = AtomicI64::new(0);
        assert!(try_claim(&last, 1_000));
        assert!(!try_claim(&last, 1_000));
        assert!(try_claim(&last, 1_005));
    }
}
