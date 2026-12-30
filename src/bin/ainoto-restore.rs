//! 백업 ZIP 복원 CLI (이슈 #150). **서버를 멈춘 상태에서** 앱 디렉터리(`apps/ainoto`)에서 실행한다.
//!
//! ```text
//! cargo run --release --bin ainoto-restore -- storage/backups/<파일>.zip --yes
//! ainoto-restore storage/backups/<파일>.zip --verify   # 바꾸지 않고 현재 DB·파일이 백업과 같은지 대조
//! ```
//!
//! 순서: ZIP 검증 → 마이그레이션 적용 → 표·컬럼 확인 → 압축 해제 → DB 교체(한 트랜잭션) → 파일 교체.
//! 기존 업로드 디렉터리는 지우지 않고 `storage/restore-<시각>/old/` 로 옮긴다.

#[path = "../app/services/backup_core.rs"]
mod backup_core;

use sqlx::migrate::Migrator;
use std::path::Path;

#[cfg(feature = "mysql")]
static MIGRATOR: Migrator = sqlx::migrate!("./migrations");
#[cfg(feature = "postgres")]
static MIGRATOR: Migrator = sqlx::migrate!("./migrations-postgres");
#[cfg(feature = "sqlite")]
static MIGRATOR: Migrator = sqlx::migrate!("./migrations-sqlite");

fn fail(msg: &str) -> ! {
    eprintln!("❌ {msg}");
    std::process::exit(1);
}

async fn connect() -> backup_core::Pool {
    let url = aileno::config::AppConfig::init().require_database_url();
    backup_core::Pool::connect(url)
        .await
        .unwrap_or_else(|e| fail(&format!("DB 연결 실패: {e}")))
}

/// 현재 DB·파일을 백업과 대조한다. 다르면 종료 코드 1.
async fn verify(zip: &Path, manifest: &backup_core::Manifest) {
    let diffs = backup_core::verify_backup(&connect().await, zip, Path::new("."))
        .await
        .unwrap_or_else(|e| fail(&format!("대조 실패: {e}")));
    if !diffs.is_empty() {
        for d in &diffs {
            eprintln!("  - {d}");
        }
        fail(&format!("백업과 다른 곳이 {}건 있습니다.", diffs.len()));
    }
    for t in manifest.tables.iter().filter(|t| t.rows > 0) {
        println!("  {} {}행", t.name, t.rows);
    }
    println!(
        "✅ 백업과 일치: 표 {}개 · 행 {}개 · 파일 {}개",
        manifest.tables.len(),
        manifest.tables.iter().map(|t| t.rows).sum::<u64>(),
        manifest.files
    );
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let yes = args.iter().any(|a| a == "--yes");
    let Some(zip) = args.iter().find(|a| !a.starts_with("--")) else {
        fail("사용법: ainoto-restore <백업.zip> [--yes | --verify]");
    };
    let zip = Path::new(zip);
    let manifest =
        backup_core::inspect(zip).unwrap_or_else(|e| fail(&format!("백업 파일 확인 실패: {e}")));
    println!(
        "백업: {} · DB {} · 마이그레이션 {} · 표 {}개 · 파일 {}개",
        manifest.created_at,
        manifest.db_kind,
        manifest.migration_version,
        manifest.tables.len(),
        manifest.files
    );
    if args.iter().any(|a| a == "--verify") {
        if yes {
            fail("--verify 와 --yes 는 함께 쓸 수 없습니다.");
        }
        return verify(zip, &manifest).await;
    }
    if !yes {
        println!("⚠️  현재 DB 의 해당 표 데이터와 업로드 디렉터리가 백업 내용으로 교체됩니다.");
        println!("   서버를 멈췄는지 확인한 뒤 --yes 를 붙여 다시 실행하세요.");
        std::process::exit(2);
    }

    let pool = connect().await;
    if let Err(e) = MIGRATOR.run(&pool).await {
        fail(&format!("마이그레이션 실패: {e}"));
    }
    let latest = MIGRATOR.iter().map(|m| m.version).max().unwrap_or(0);
    match backup_core::restore_backup(&pool, zip, Path::new("."), latest).await {
        Ok(r) => {
            println!("✅ 복원 완료: 표 {}개 · 행 {}개 · 파일 {}개", r.tables, r.rows, r.files);
            println!("   기존 파일은 {} 에 옮겨 두었습니다. 확인 뒤 직접 지우세요.", r.old_dir.display());
        }
        Err(e) => fail(&format!("복원 실패: {e}\n   DB 는 변경되지 않았을 수 있습니다(트랜잭션 롤백). 파일 이동 단계 오류면 위 안내를 따르세요.")),
    }
}
