//! 레거시 본문 이미지 이전(이슈 #111): `cargo spark db:seed LegacyImageMigration`
//! 앱 폴더(`apps/ainoto`)에서 실행한다. 멱등이라 여러 번 돌려도 안전하다.

use crate::app::services::legacy_image_migration;
use crate::framework::core::AppError;
use crate::framework::db::DbPool;

pub async fn run(db: &DbPool) -> Result<(), AppError> {
    let r = legacy_image_migration::run(db).await?;
    tracing::info!(
        moved = r.moved,
        posts_rewritten = r.posts_rewritten,
        missing = r.missing,
        "LegacyImageMigration 결과"
    );
    Ok(())
}
