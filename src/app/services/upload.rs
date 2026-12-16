//! 이미지·첨부파일 업로드 도메인 로직 (이슈 #77, TRD §6.4).
//! 검증·파일명 정제는 순수 함수로, 디스크/DB 반영은 비동기 함수로 둔다.
//!
//! 저장 위치
//! - 본문 이미지: `storage/images/` (정적 서빙 밖). 본문에는 `/img/<files.id>` 로 박히고 `GET /img/:id` 가
//!   `can_read` 확인 후에만 내려준다. (#101 이전 업로드는 `public/uploads/board/img/` 에 남아 있다 — 레거시)
//! - 첨부파일: `storage/attachments/` (정적 서빙 밖). `GET /files/:id` 가 `can_read` 확인 후에만 내려준다.

use crate::framework::db::DbPool;
use crate::framework::dialect::{interval, SIGNED};
use crate::framework::upload::UploadedFile;
use std::path::PathBuf;

pub const MAX_ATTACHMENTS: usize = 5;
pub const IMAGE_DIR: &str = "storage/images";
pub const ATTACH_DIR: &str = "storage/attachments";
/// #101 이전 본문 이미지(정적 경로). 새 업로드는 쓰지 않지만 기존 행의 디스크 접근용으로 허용한다.
const LEGACY_IMAGE_PREFIX: &str = "public/uploads/";
pub(crate) const IMAGE_PREFIX: &str = "storage/images/";
const ATTACH_PREFIX: &str = "storage/attachments/";
/// 미연결(고아) 파일을 정리하기까지의 유예 시간
pub const ORPHAN_HOURS: i64 = 24;

const IMAGE_EXTS: &[&str] = &["jpg", "jpeg", "png", "gif", "webp"];
const IMAGE_MIMES: &[&str] = &["image/jpeg", "image/png", "image/gif", "image/webp"];
const ATTACH_EXTS: &[&str] = &[
    "pdf", "txt", "csv", "zip", "7z", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "hwp", "hwpx",
    "jpg", "jpeg", "png", "gif", "webp",
];
const ATTACH_MIMES: &[&str] = &[
    "application/pdf",
    "text/plain",
    "text/csv",
    "application/zip",
    "application/x-zip-compressed",
    "application/x-7z-compressed",
    "application/msword",
    "application/vnd.ms-excel",
    "application/vnd.ms-powerpoint",
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
    "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    "application/x-hwp",
    "application/haansofthwp",
    "application/vnd.hancom.hwp",
    "application/vnd.hancom.hwpx",
    "application/octet-stream",
    "image/jpeg",
    "image/png",
    "image/gif",
    "image/webp",
];

fn max_bytes(key: &str, default_mb: usize) -> usize {
    std::env::var(key)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(default_mb)
        * 1024
        * 1024
}

pub fn image_max_bytes() -> usize {
    max_bytes("UPLOAD_IMAGE_MAX_MB", 5)
}

/// 글에 연결되지 않은 이미지 한도(사용자별 개수, 이슈 #102). `UPLOAD_ORPHAN_MAX` (기본 20)
pub fn orphan_max_count() -> i64 {
    std::env::var("UPLOAD_ORPHAN_MAX")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(20)
}

/// 글에 연결되지 않은 이미지 총용량 한도(사용자별). `UPLOAD_ORPHAN_MAX_MB` (기본 50)
pub fn orphan_max_total_bytes() -> i64 {
    max_bytes("UPLOAD_ORPHAN_MAX_MB", 50) as i64
}

/// 분당 이미지 업로드 횟수 한도(사용자별). `UPLOAD_RATE_PER_MIN` (기본 30)
pub fn upload_rate_per_min() -> i64 {
    std::env::var("UPLOAD_RATE_PER_MIN")
        .ok()
        .and_then(|v| v.trim().parse::<i64>().ok())
        .filter(|v| *v > 0)
        .unwrap_or(30)
}

/// 사용자의 미연결 이미지 `(개수, 총 바이트)`. 운영자 페이지가 참조하는 파일(비공개 페이지 포함)은
/// 정리 대상이 아닌 사용 중 파일이라 세지 않는다(이슈 #263).
pub async fn orphan_usage(pool: &DbPool, user_id: i64) -> Result<(i64, i64), sqlx::Error> {
    let files: Vec<(i64, String, i64)> = crate::framework::dialect::query_as(&format!(
        "SELECT id, path, CAST(size AS {SIGNED}) FROM files \
         WHERE user_id = ? AND kind = 'image' AND post_id IS NULL"
    ))
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    if files.is_empty() {
        return Ok((0, 0));
    }
    let pages: Vec<String> = crate::framework::dialect::query_scalar("SELECT content FROM pages")
        .fetch_all(pool)
        .await?;
    Ok(files
        .iter()
        .filter(|(id, path, _)| !pages.iter().any(|c| content_refs(c, *id, path)))
        .fold((0, 0), |(n, total), (_, _, size)| (n + 1, total + size)))
}

pub fn attachment_max_bytes() -> usize {
    max_bytes("UPLOAD_FILE_MAX_MB", 10)
}

/// 파일 앞부분(매직 바이트)이 확장자가 말하는 이미지 형식과 맞는지
pub(crate) fn image_magic_ok(ext: &str, b: &[u8]) -> bool {
    match ext {
        "jpg" | "jpeg" => b.starts_with(&[0xFF, 0xD8, 0xFF]),
        "png" => b.starts_with(&[0x89, b'P', b'N', b'G']),
        "gif" => b.starts_with(b"GIF8"),
        "webp" => b.len() >= 12 && &b[0..4] == b"RIFF" && &b[8..12] == b"WEBP",
        _ => false,
    }
}

/// 본문 이미지 검증. 실패하면 사용자에게 보일 메시지(422).
pub fn validate_image(f: &UploadedFile) -> Result<(), String> {
    if !f.is_valid_ext(IMAGE_EXTS) || !f.is_valid_mime(IMAGE_MIMES) {
        return Err("jpg, png, gif, webp 이미지만 올릴 수 있습니다.".to_string());
    }
    if f.size() == 0 || f.size() > image_max_bytes() {
        return Err(format!(
            "이미지는 {}MB 이하만 올릴 수 있습니다.",
            image_max_bytes() / 1024 / 1024
        ));
    }
    if !image_magic_ok(&f.extension(), &f.bytes) {
        return Err("이미지 파일이 올바르지 않습니다.".to_string());
    }
    Ok(())
}

/// 첨부파일 검증. 확장자는 허용 목록(프레임워크 차단 목록은 저장 시 추가로 적용된다).
pub fn validate_attachment(f: &UploadedFile) -> Result<(), String> {
    let name = sanitize_filename(&f.filename);
    if !f.is_valid_ext(ATTACH_EXTS) || !f.is_valid_mime(ATTACH_MIMES) {
        return Err(format!("허용되지 않는 첨부파일 형식입니다: {name}"));
    }
    if f.size() == 0 || f.size() > attachment_max_bytes() {
        return Err(format!(
            "첨부파일은 {}MB 이하만 올릴 수 있습니다: {name}",
            attachment_max_bytes() / 1024 / 1024
        ));
    }
    Ok(())
}

/// 개수·각 파일 검증. `existing` 은 이미 붙어 있는 첨부 수.
pub fn validate_attachments(files: &[&UploadedFile], existing: usize) -> Result<(), String> {
    if existing + files.len() > MAX_ATTACHMENTS {
        return Err(format!(
            "첨부파일은 글당 최대 {MAX_ATTACHMENTS}개까지 올릴 수 있습니다."
        ));
    }
    files.iter().try_for_each(|f| validate_attachment(f))
}

/// 사용자 제공 파일명 정제: 경로 구분자·따옴표·제어문자 제거, 길이 제한. 비면 `file`.
pub fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && !matches!(c, '"' | '<' | '>' | ':' | '*' | '?' | '|' | ';'))
        .collect();
    let cleaned = cleaned.trim().trim_start_matches('.');
    // 255 바이트 컬럼 안에 들어가도록 글자 수로 제한
    let cut: String = cleaned.chars().take(100).collect();
    if cut.is_empty() {
        "file".to_string()
    } else {
        cut
    }
}

/// `Content-Disposition: attachment` 값(ASCII 대체 이름 + RFC 5987 `filename*`)
pub fn content_disposition(name: &str) -> String {
    let clean = sanitize_filename(name);
    let ascii: String = clean
        .chars()
        .map(|c| if c.is_ascii() && c != '%' { c } else { '_' })
        .collect();
    format!(
        "attachment; filename=\"{ascii}\"; filename*=UTF-8''{}",
        crate::app::services::auth::percent_encode(&clean)
    )
}

/// `files.path` → 디스크 경로. 허용된 두 저장소 밖이거나 `..` 이 있으면 None.
pub fn disk_path(path: &str) -> Option<PathBuf> {
    let p = path.trim_start_matches('/');
    let ok_prefix = p.starts_with(LEGACY_IMAGE_PREFIX)
        || p.starts_with(IMAGE_PREFIX)
        || p.starts_with(ATTACH_PREFIX);
    if !ok_prefix || p.split('/').any(|s| s == ".." || s.is_empty()) {
        return None;
    }
    Some(PathBuf::from(p))
}

/// 디스크 파일 삭제(best-effort). 이미 없으면 무시한다.
pub async fn remove_disk(path: &str) {
    let Some(p) = disk_path(path) else {
        tracing::warn!("허용되지 않는 파일 경로라 디스크 삭제를 건너뜁니다");
        return;
    };
    if let Err(e) = tokio::fs::remove_file(&p).await {
        if e.kind() != std::io::ErrorKind::NotFound {
            tracing::warn!(error = %e, "디스크 파일 삭제 실패");
        }
    }
}

/// 본문 이미지의 웹 경로. 권한은 `GET /img/:id` 가 판정한다.
pub fn image_url(id: i64) -> String {
    format!("/img/{id}")
}

/// 확장자로 응답 Content-Type 을 정한다(업로드 때 이미 화이트리스트 검증됨). 모르면 None.
pub fn image_mime(ext: &str) -> Option<&'static str> {
    match ext.to_ascii_lowercase().as_str() {
        "jpg" | "jpeg" => Some("image/jpeg"),
        "png" => Some("image/png"),
        "gif" => Some("image/gif"),
        "webp" => Some("image/webp"),
        _ => None,
    }
}

/// 본문 이미지를 비공개 저장소(`storage/images/`)에 쓰고 `files` 행을 만든다(post_id NULL). 행 id 를 돌려준다.
pub async fn save_image(pool: &DbPool, user_id: i64, f: &UploadedFile) -> Result<i64, String> {
    let ext = f.extension();
    let rel = format!("{IMAGE_PREFIX}{}.{ext}", uuid::Uuid::new_v4());
    let disk = disk_path(&rel).ok_or("저장 경로 오류")?;
    tokio::fs::create_dir_all(IMAGE_DIR)
        .await
        .map_err(|e| format!("이미지 폴더 생성 실패: {e}"))?;
    tokio::fs::write(&disk, &f.bytes)
        .await
        .map_err(|e| format!("이미지 저장 실패: {e}"))?;
    let res = crate::framework::dialect::insert_id(
        "INSERT INTO files (user_id, kind, original_name, path, mime, size) \
         VALUES (?, 'image', ?, ?, ?, ?)",
    )
    .bind(user_id)
    .bind(sanitize_filename(&f.filename))
    .bind(&rel)
    .bind(&f.content_type)
    .bind(f.size() as i64)
    .fetch(pool)
    .await;
    match res {
        Ok(r) => Ok(r as i64),
        Err(e) => {
            remove_disk(&rel).await;
            Err(e.to_string())
        }
    }
}

/// 첨부파일을 비공개 저장소에 쓰고 `files` 행을 만든다. 만든 행의 id 와 저장 경로를 돌려준다.
pub async fn save_attachment(
    pool: &DbPool,
    post_id: i64,
    user_id: i64,
    f: &UploadedFile,
) -> Result<i64, String> {
    let ext = f.extension();
    let rel = format!("{ATTACH_PREFIX}{}.{ext}", uuid::Uuid::new_v4());
    let disk = disk_path(&rel).ok_or("저장 경로 오류")?;
    tokio::fs::create_dir_all(ATTACH_DIR)
        .await
        .map_err(|e| format!("첨부 폴더 생성 실패: {e}"))?;
    tokio::fs::write(&disk, &f.bytes)
        .await
        .map_err(|e| format!("첨부 저장 실패: {e}"))?;
    let res = crate::framework::dialect::insert_id(
        "INSERT INTO files (post_id, user_id, kind, original_name, path, mime, size) \
         VALUES (?, ?, 'attachment', ?, ?, ?, ?)",
    )
    .bind(post_id)
    .bind(user_id)
    .bind(sanitize_filename(&f.filename))
    .bind(&rel)
    .bind(&f.content_type)
    .bind(f.size() as i64)
    .fetch(pool)
    .await;
    match res {
        Ok(r) => Ok(r as i64),
        Err(e) => {
            remove_disk(&rel).await;
            Err(e.to_string())
        }
    }
}

/// 글에 붙은 첨부 수
pub async fn attachment_count(pool: &DbPool, post_id: i64) -> Result<usize, sqlx::Error> {
    let n: i64 = crate::framework::dialect::query_scalar(
        "SELECT COUNT(*) FROM files WHERE post_id = ? AND kind = 'attachment'",
    )
    .bind(post_id)
    .fetch_one(pool)
    .await?;
    Ok(n as usize)
}

/// 본문이 이 이미지를 참조하는가: `/img/<id>`(속성·CSS `url()` 모두) 또는 레거시 `/public/uploads/..` 경로.
fn content_refs(content: &str, id: i64, path: &str) -> bool {
    let url = format!("/img/{id}");
    content
        .match_indices(&url)
        .any(|(i, _)| !content[i + url.len()..].starts_with(|c: char| c.is_ascii_digit()))
        || (path.starts_with('/') && content.contains(path))
}

/// 운영자 페이지 본문이 이 파일을 참조하는가. `enabled_only` 면 공개 페이지만 본다.
pub async fn page_referenced(
    pool: &DbPool,
    id: i64,
    path: &str,
    enabled_only: bool,
) -> Result<bool, sqlx::Error> {
    // LIKE 는 후보를 좁히는 용도. 최종 판정은 `content_refs`
    let contents: Vec<String> = crate::framework::dialect::query_scalar(
        "SELECT content FROM pages WHERE (content LIKE ? OR content LIKE ?) \
         AND (enabled = ? OR enabled = ?)",
    )
    .bind(format!("%/img/{id}%"))
    .bind(format!("%{path}%"))
    .bind(true)
    .bind(enabled_only)
    .fetch_all(pool)
    .await?;
    Ok(contents.iter().any(|c| content_refs(c, id, path)))
}

/// 페이지 본문에서 참조가 빠진 미연결 파일은 `created_at` 을 지금으로 돌려, 정리 유예(24시간)를 다시 시작한다.
pub async fn release_page_refs(pool: &DbPool, old: &str, new: &str) -> Result<(), sqlx::Error> {
    let rows: Vec<(i64, String)> =
        crate::framework::dialect::query_as("SELECT id, path FROM files WHERE post_id IS NULL")
            .fetch_all(pool)
            .await?;
    for (id, path) in rows {
        if content_refs(old, id, &path) && !content_refs(new, id, &path) {
            crate::framework::dialect::query(
                "UPDATE files SET created_at = CURRENT_TIMESTAMP WHERE id = ?",
            )
            .bind(id)
            .execute(pool)
            .await?;
        }
    }
    Ok(())
}

/// 글에도 운영자 페이지에도 연결되지 않은 채 `ORPHAN_HOURS` 가 지난 파일을 디스크·DB 에서 지운다. 지운 행 수를 돌려준다.
pub async fn purge_orphan_files(pool: &DbPool) -> Result<u64, sqlx::Error> {
    let rows: Vec<(i64, String)> = crate::framework::dialect::query_as(&format!(
        "SELECT id, path FROM files WHERE post_id IS NULL \
         AND created_at < (NOW() - {iv0})",
        iv0 = interval("?", "HOUR")
    ))
    .bind(ORPHAN_HOURS)
    .fetch_all(pool)
    .await?;
    let mut n = 0;
    for (id, path) in rows {
        if page_referenced(pool, id, &path, false).await? {
            continue;
        }
        remove_disk(&path).await;
        n += crate::framework::dialect::query("DELETE FROM files WHERE id = ? AND post_id IS NULL")
            .bind(id)
            .execute(pool)
            .await?
            .rows_affected();
    }
    Ok(n)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Bytes;

    fn file(name: &str, mime: &str, bytes: &[u8]) -> UploadedFile {
        UploadedFile {
            filename: name.into(),
            content_type: mime.into(),
            bytes: Bytes::copy_from_slice(bytes),
        }
    }

    const PNG: &[u8] = &[0x89, b'P', b'N', b'G', 1, 2, 3];

    #[test]
    fn image_validation() {
        assert!(validate_image(&file("a.png", "image/png", PNG)).is_ok());
        assert!(validate_image(&file("a.PNG", "IMAGE/PNG", PNG)).is_ok());
        // 확장자·MIME·매직 바이트·크기 위반
        assert!(validate_image(&file("a.svg", "image/svg+xml", b"<svg/>")).is_err());
        assert!(validate_image(&file("a.png", "text/html", PNG)).is_err());
        assert!(validate_image(&file("a.png", "image/png", b"<html>")).is_err());
        assert!(validate_image(&file("a.png", "image/png", b"")).is_err());
        let big = [PNG, &vec![0u8; image_max_bytes()]].concat();
        assert!(validate_image(&file("a.png", "image/png", &big)).is_err());
        assert!(validate_image(&file("noext", "image/png", PNG)).is_err());
    }

    #[test]
    fn attachment_validation() {
        assert!(validate_attachment(&file("a.pdf", "application/pdf", b"x")).is_ok());
        assert!(validate_attachment(&file("a.zip", "application/octet-stream", b"x")).is_ok());
        for bad in ["a.html", "a.php", "a.exe", "a.svg", "a.js", "a"] {
            assert!(
                validate_attachment(&file(bad, "application/octet-stream", b"x")).is_err(),
                "{bad}"
            );
        }
        assert!(validate_attachment(&file("a.pdf", "text/html", b"x")).is_err());
        let big = vec![0u8; attachment_max_bytes() + 1];
        assert!(validate_attachment(&file("a.pdf", "application/pdf", &big)).is_err());
    }

    #[test]
    fn attachment_count_limit() {
        let f = file("a.pdf", "application/pdf", b"x");
        let five: Vec<&UploadedFile> = vec![&f; 5];
        let six: Vec<&UploadedFile> = vec![&f; 6];
        assert!(validate_attachments(&five, 0).is_ok());
        assert!(validate_attachments(&six, 0).is_err());
        assert!(validate_attachments(&[&f], 5).is_err());
        assert!(validate_attachments(&[&f], 4).is_ok());
    }

    #[test]
    fn filename_sanitizing() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_filename("C:\\x\\a.pdf"), "a.pdf");
        assert_eq!(sanitize_filename("a\"b\r\nc.pdf"), "abc.pdf");
        assert_eq!(sanitize_filename(".hidden"), "hidden");
        assert_eq!(sanitize_filename("  "), "file");
        assert_eq!(sanitize_filename(&"가".repeat(300)).chars().count(), 100);
    }

    #[test]
    fn disposition_is_attachment_and_safe() {
        let d = content_disposition("보고서\"\r\n.pdf");
        assert!(d.starts_with("attachment; filename=\""));
        assert!(!d.contains('\r') && !d.contains('\n'));
        assert!(d.contains("filename*=UTF-8''"));
    }

    #[test]
    fn disk_path_mapping() {
        assert_eq!(
            disk_path("/public/uploads/board/img/a.png"),
            Some(PathBuf::from("public/uploads/board/img/a.png"))
        );
        assert_eq!(
            disk_path("storage/attachments/a.pdf"),
            Some(PathBuf::from("storage/attachments/a.pdf"))
        );
        assert!(disk_path("/public/uploads/../../.env").is_none());
        assert!(disk_path("/etc/passwd").is_none());
        assert!(disk_path("/public/vendor/x.js").is_none());
    }
}
