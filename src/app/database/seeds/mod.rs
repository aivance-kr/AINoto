use crate::framework::core::AppError;
use crate::framework::db::DbPool;

pub mod admin_seeder;
pub mod legacy_image_seeder;
pub mod perf_seeder;
pub mod test_seeder;
// [MODULES]

// 스캐폴딩(make:seeder)이 [MATCHES] 마커에 분기를 추가하므로 단일 match를 유지한다.
#[allow(clippy::match_single_binding)]
pub async fn run_seeder(name: &str, db: &DbPool) -> Result<(), AppError> {
    let _ = db;
    match name {
        "AdminSeeder" | "admin_seeder" => admin_seeder::run(db).await,
        "TestSeeder" | "test_seeder" => test_seeder::run(db).await,
        "LegacyImageMigration" | "legacy_image_seeder" => legacy_image_seeder::run(db).await,
        "PerfSeeder" | "perf_seeder" => perf_seeder::run(db).await,
        "PerfCleanup" | "perf_cleanup" => perf_seeder::cleanup(db).await,
        // [MATCHES]
        _ => Err(AppError::msg(format!("존재하지 않는 시더입니다: {name}"))),
    }
}
