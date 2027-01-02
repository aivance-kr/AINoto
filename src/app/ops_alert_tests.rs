//! 운영 점검 알림의 상태 전환 테스트 (이슈 #137). DB 필요: schema_tests.rs 와 같은 환경변수.

use crate::app::login_tests::with_app;
use crate::app::services::ops_alert::newly_warned;
use crate::app::services::ops_health::{Check, Level};
use crate::framework::db::DbPool;

async fn turned(pool: &DbPool, check: Check) -> usize {
    newly_warned(pool, &[check]).await.unwrap().len()
}

fn disk(warn: bool) -> Check {
    Check::new("디스크 여유", warn, "-".into(), "-")
}

#[tokio::test]
async fn alerts_once_per_ok_to_warn_transition() {
    with_app(|_c, pool| async move {
        assert_eq!(turned(&pool, disk(false)).await, 0, "처음 정상");
        assert_eq!(turned(&pool, disk(true)).await, 1, "정상 → 주의");
        assert_eq!(turned(&pool, disk(true)).await, 0, "주의가 이어짐");
        assert_eq!(turned(&pool, disk(false)).await, 0, "정상으로 돌아옴");
        assert_eq!(turned(&pool, disk(true)).await, 1, "다시 주의");
    })
    .await;
}

#[tokio::test]
async fn first_observation_is_only_a_baseline() {
    with_app(|_c, pool| async move {
        assert_eq!(turned(&pool, disk(true)).await, 0, "직전 상태 없음");
        assert_eq!(turned(&pool, disk(false)).await, 0);
        assert_eq!(turned(&pool, disk(true)).await, 1);
    })
    .await;
}

#[tokio::test]
async fn unknown_and_not_applicable_keep_previous_state() {
    with_app(|_c, pool| async move {
        let unknown = || Check::unknown("디스크 여유", "-");
        let none = || {
            let mut c = disk(false);
            c.level = Level::None;
            c
        };
        turned(&pool, disk(false)).await;
        assert_eq!(turned(&pool, unknown()).await, 0, "정상 → 확인 불가");
        assert_eq!(turned(&pool, disk(true)).await, 1, "확인 불가 뒤의 주의");
        assert_eq!(turned(&pool, unknown()).await, 0);
        assert_eq!(turned(&pool, none()).await, 0);
        assert_eq!(
            turned(&pool, disk(true)).await,
            0,
            "주의가 이어진 것으로 본다"
        );
    })
    .await;
}

#[tokio::test]
async fn concurrent_instances_alert_once() {
    with_app(|_c, pool| async move {
        turned(&pool, disk(false)).await;
        let (a, b, c) = tokio::join!(
            turned(&pool, disk(true)),
            turned(&pool, disk(true)),
            turned(&pool, disk(true))
        );
        assert_eq!(a + b + c, 1);
    })
    .await;
}
