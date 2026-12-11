use crate::app::services::backup;
use crate::framework::{core::AppState, worker::Job};
use async_trait::async_trait;
use serde::{Deserialize, Serialize};

/// 백업 1건 생성(이슈 #150). 같은 잡이 두 번 돌아도 `pending → running` 선점에 실패한 쪽은 아무것도 하지 않는다.
/// 생성 실패는 백업 행에 기록하고 `Ok` 로 끝낸다(재시도해도 같은 원인이고 다른 잡에 영향을 주지 않는다).
#[derive(Debug, Serialize, Deserialize)]
pub struct BackupCreateJob {
    pub backup_id: i64,
}

#[async_trait]
impl Job for BackupCreateJob {
    fn name() -> &'static str {
        "BackupCreateJob"
    }

    async fn handle(&self, state: &AppState) -> Result<(), String> {
        backup::run(&state.db, self.backup_id).await;
        Ok(())
    }

    fn max_retries(&self) -> u32 {
        0
    }
}
