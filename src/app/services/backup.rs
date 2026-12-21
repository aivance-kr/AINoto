//! 운영자 백업 관리 (이슈 #150). ZIP 생성·복원 자체는 `backup_core` 가 맡고,
//! 여기서는 목록(`backups` 표)·상태 전이·보관 정리·파일 경로 선택을 다룬다.
//! 복원은 화면에 두지 않는다 — `ainoto-restore` 바이너리(서버를 멈춘 상태)로만 한다.

use super::backup_core as core;
use crate::app::models::backup::Backup;
use crate::framework::db::{DbPool, Model};
use crate::framework::db_value::DbValue;
use crate::framework::dialect;
use std::path::PathBuf;

/// 백업 파일 디렉터리. 정적 서빙 밖이고 `BACKUP_DIRS` 에도 없다.
pub const DIR: &str = "storage/backups";
/// 보관 개수 기본값(`BACKUP_KEEP` 으로 바꾼다)
pub const DEFAULT_KEEP: usize = 7;
/// 생성 중(running)으로 이만큼 지나면 서버가 죽은 것으로 보고 실패 처리한다
const STALE_MINUTES: i64 = 60;

pub fn keep() -> usize {
    std::env::var("BACKUP_KEEP")
        .ok()
        .and_then(|v| v.parse().ok())
        .filter(|n| *n > 0)
        .unwrap_or(DEFAULT_KEEP)
}

/// `ainoto-backup-<YYYYMMDD>-<HHMMSS>-<8hex>.zip` 형태만 허용한다(경로 조작 방지).
pub fn valid_filename(name: &str) -> bool {
    let Some(rest) = name
        .strip_prefix("ainoto-backup-")
        .and_then(|n| n.strip_suffix(".zip"))
    else {
        return false;
    };
    let parts: Vec<&str> = rest.split('-').collect();
    parts.len() == 3
        && parts[0].len() == 8
        && parts[1].len() == 6
        && parts[2].len() == 8
        && parts
            .iter()
            .all(|p| p.chars().all(|c| c.is_ascii_hexdigit()))
}

/// DB 의 파일명으로만 경로를 만든다.
pub fn path_of(b: &Backup) -> Option<PathBuf> {
    valid_filename(&b.filename).then(|| PathBuf::from(DIR).join(&b.filename))
}

fn new_filename() -> String {
    let id = uuid::Uuid::new_v4().simple().to_string();
    format!(
        "ainoto-backup-{}-{}.zip",
        chrono::Utc::now().format("%Y%m%d-%H%M%S"),
        &id[..8]
    )
}

/// 새 백업 요청 행을 만든다. 이미 만드는 중인 백업이 있으면 `Err`.
pub async fn request(db: &DbPool) -> Result<i64, String> {
    let busy: i64 = dialect::query_scalar(
        "SELECT COUNT(*) FROM backups WHERE status IN ('pending', 'running')",
    )
    .fetch_one(db)
    .await
    .map_err(|e| e.to_string())?;
    if busy > 0 {
        return Err("이미 생성 중인 백업이 있습니다.".into());
    }
    Backup::insert(db, &[("filename", DbValue::from(new_filename()))])
        .await
        .map(|id| id as i64)
        .map_err(|e| e.to_string())
}

/// 잡 본문. `pending → running` 선점에 실패하면(이미 처리됨·삭제됨) 그냥 끝낸다.
pub async fn run(db: &DbPool, id: i64) {
    let claimed =
        dialect::query("UPDATE backups SET status = 'running' WHERE id = ? AND status = 'pending'")
            .bind(id)
            .execute(db)
            .await
            .map(|r| r.rows_affected())
            .unwrap_or(0);
    if claimed == 0 {
        return;
    }
    let Ok(Some(b)) = Backup::find(db, id).await else {
        return;
    };
    let result = build(db, &b).await;
    let (status, size, error) = match result {
        Ok(size) => ("ready", size, None),
        Err(e) => {
            tracing::error!(backup_id = id, error = %e, "백업 생성 실패");
            ("failed", 0, Some(e.chars().take(250).collect::<String>()))
        }
    };
    let _ = dialect::query(
        "UPDATE backups SET status = ?, size_bytes = ?, error = ?, finished_at = CURRENT_TIMESTAMP WHERE id = ?",
    )
    .bind(status)
    .bind(size)
    .bind(error)
    .bind(id)
    .execute(db)
    .await;
}

async fn build(db: &DbPool, b: &Backup) -> Result<i64, String> {
    let path = path_of(b).ok_or("잘못된 백업 파일명")?;
    tokio::fs::create_dir_all(DIR)
        .await
        .map_err(|e| e.to_string())?;
    let part = path.with_extension("zip.part");
    let made = core::create_backup(db, &part, std::path::Path::new(".")).await;
    if let Err(e) = made {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(e);
    }
    tokio::fs::rename(&part, &path)
        .await
        .map_err(|e| e.to_string())?;
    let len = tokio::fs::metadata(&path)
        .await
        .map_err(|e| e.to_string())?
        .len();
    Ok(i64::try_from(len).unwrap_or(i64::MAX))
}

pub async fn list(db: &DbPool) -> Result<Vec<Backup>, String> {
    Backup::query()
        .order_by("id", "DESC")
        .get(db)
        .await
        .map_err(|e| e.to_string())
}

/// 행과 파일을 지운다(파일은 best-effort).
pub async fn delete(db: &DbPool, b: &Backup) -> Result<(), String> {
    if let Some(p) = path_of(b) {
        let _ = tokio::fs::remove_file(p).await;
    }
    Backup::delete(db, b.id)
        .await
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// 크론: 오래 멈춘 running 을 실패 처리하고, ready 가 `keep` 개를 넘으면 오래된 것부터 지운다.
/// 대상은 `backups` 표에 있는 백업뿐이다. 반환값은 지운 개수.
pub async fn prune(db: &DbPool, keep: usize) -> Result<usize, String> {
    let stale = format!(
        "UPDATE backups SET status = 'failed', error = '생성 중 중단됨', finished_at = CURRENT_TIMESTAMP \
         WHERE status = 'running' AND created_at < {} - {}",
        dialect::UTC_NOW,
        dialect::interval("?", "MINUTE")
    );
    let _ = dialect::query(sqlx::AssertSqlSafe(stale.as_str()))
        .bind(STALE_MINUTES)
        .execute(db)
        .await;
    let ready = Backup::query()
        .where_eq("status", "ready")
        .order_by("id", "DESC")
        .get(db)
        .await
        .map_err(|e| e.to_string())?;
    let mut n = 0;
    for b in ready.iter().skip(keep) {
        delete(db, b).await?;
        n += 1;
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::valid_filename;

    #[test]
    fn filename_allowlist() {
        assert!(valid_filename("ainoto-backup-20261211-101500-0a1b2c3d.zip"));
        assert!(!valid_filename(
            "../ainoto-backup-20261211-101500-0a1b2c3d.zip"
        ));
        assert!(!valid_filename(
            "ainoto-backup-20261211-101500-0a1b2c3d.zip.part"
        ));
        assert!(!valid_filename("ainoto-backup-x.zip"));
        assert!(!valid_filename(
            "ainoto-backup-20261211-101500-0a1b2c3/.zip"
        ));
    }
}
