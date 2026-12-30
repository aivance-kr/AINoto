//! #101 이전 본문 이미지(정적 경로 `public/uploads/..`)를 비공개 저장소(`storage/images/`)로 옮긴다 (이슈 #111).
//! `cargo spark db:seed LegacyImageMigration` 로 실행한다. 앱 폴더(`apps/ainoto`, 업로드 상대경로 기준)에서 돌린다.
//!
//! 멱등: 이미 `storage/%` 로 옮긴 행은 건드리지 않는다. 순서는 (1) 본문 URL 재작성 → (2) 파일 이동 → (3) `files.path` 갱신.
//! 중간에 죽어도 `/img/<id>` 는 레거시 경로 행도 서빙하므로 깨지지 않고, 재실행하면 이어서 끝난다.

use crate::app::services::upload as up;
use crate::framework::db::DbPool;

/// 실행 결과 집계
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// 비공개 저장소로 옮겨 경로를 갱신한 이미지 수
    pub moved: usize,
    /// 본문 URL 을 `/img/<id>` 로 바꾼 글 수(이미지별 UPDATE 로 영향받은 행의 합)
    pub posts_rewritten: u64,
    /// 디스크에 파일이 없어 건너뛴 이미지 수(행은 그대로 둔다)
    pub missing: usize,
}

/// 레거시 이미지 행(`files.path` 가 `public/uploads/` 아래)을 모두 이전한다.
pub async fn run(pool: &DbPool) -> Result<Report, sqlx::Error> {
    let rows: Vec<(i64, String)> = crate::framework::dialect::query_as(
        "SELECT id, path FROM files WHERE kind = 'image' \
         AND (path LIKE 'public/uploads/%' OR path LIKE '/public/uploads/%') ORDER BY id",
    )
    .fetch_all(pool)
    .await?;

    let mut report = Report::default();
    for (id, path) in rows {
        match migrate_one(pool, id, &path).await? {
            Outcome::Moved(posts) => {
                report.moved += 1;
                report.posts_rewritten += posts;
            }
            Outcome::Missing => {
                tracing::warn!(
                    file_id = id,
                    "레거시 이미지 파일이 디스크에 없어 건너뜁니다"
                );
                report.missing += 1;
            }
        }
    }
    tracing::info!(?report, "레거시 본문 이미지 이전 완료");
    Ok(report)
}

enum Outcome {
    Moved(u64),
    Missing,
}

async fn migrate_one(pool: &DbPool, id: i64, path: &str) -> Result<Outcome, sqlx::Error> {
    let old_disk = up::disk_path(path);
    let name = path.rsplit('/').next().unwrap_or_default();
    let new_rel = format!("{}{name}", up::IMAGE_PREFIX);
    let (Some(old_disk), Some(new_disk)) = (old_disk, up::disk_path(&new_rel)) else {
        return Ok(Outcome::Missing);
    };
    let old_exists = old_disk.exists();
    let new_exists = new_disk.exists();
    if !old_exists && !new_exists {
        return Ok(Outcome::Missing);
    }

    // (1) 본문 URL 재작성: 이후 파일 이동 전에 죽어도 /img/<id> 는 레거시 경로 행을 서빙한다.
    let web = format!("/{}", path.trim_start_matches('/'));
    let rewritten = crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE posts SET content = REPLACE(content, ?, ?) WHERE {}",
        crate::app::services::db_compat::contains("content")
    )))
    .bind(format!("src=\"{web}\""))
    .bind(format!("src=\"{}\"", up::image_url(id)))
    .bind(format!("src=\"{web}\""))
    .execute(pool)
    .await?
    .rows_affected();

    // (2) 파일 이동. 이전 실행이 이미 옮겼다면(old 없음, new 있음) 건너뛴다.
    let final_rel = if old_exists {
        // 같은 이름이 이미 있으면(다른 파일) 충돌을 피해 새 이름을 쓴다.
        let target_rel = if new_exists {
            let ext = name.rsplit('.').next().unwrap_or("png");
            format!("{}{}.{ext}", up::IMAGE_PREFIX, uuid::Uuid::new_v4())
        } else {
            new_rel
        };
        let target = up::disk_path(&target_rel).ok_or(sqlx::Error::Protocol("경로 오류".into()))?;
        tokio::fs::create_dir_all(up::IMAGE_DIR)
            .await
            .map_err(sqlx::Error::Io)?;
        tokio::fs::rename(&old_disk, &target)
            .await
            .map_err(sqlx::Error::Io)?;
        target_rel
    } else {
        new_rel
    };

    // (3) 경로 갱신
    crate::framework::dialect::query("UPDATE files SET path = ? WHERE id = ?")
        .bind(&final_rel)
        .bind(id)
        .execute(pool)
        .await?;
    Ok(Outcome::Moved(rewritten))
}
