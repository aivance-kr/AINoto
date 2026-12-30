//! 런타임 테마 관리 (이슈 #116). HTTP 에 의존하지 않는다.
//! - 내장 테마(`builtin`): 앱 바이너리에 내장된 `themes/<slug>/` 뷰와 `/public/themes/<slug>` 정적 파일.
//! - 업로드 테마: 뷰는 비공개 저장소(`storage/themes/<slug>/views`), 정적 파일은 `public/uploads/themes/<slug>`.
//! - 활성 테마는 항상 정확히 1개. 적용은 `aileno::theme::set_overlay` 로 재시작 없이 바뀐다.

use crate::app::models::theme::{Theme, ThemeId};
use crate::app::services::db_compat::for_update;
use crate::framework::db::DbPool;
use aileno::theme::{set_overlay, ThemeOverlay};
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const THEME_DIR: &str = "storage/themes";
pub const THEME_ASSET_DIR: &str = "public/uploads/themes";

const MAX_ZIP_BYTES: usize = 5 << 20;
const MAX_ENTRIES: usize = 200;
const MAX_ENTRY_BYTES: u64 = 2 << 20;
const MAX_TOTAL_BYTES: u64 = 10 << 20;
const PUBLIC_EXTS: [&str; 9] = [
    "css", "png", "jpg", "jpeg", "gif", "webp", "woff", "woff2", "ttf",
];
const REQUIRED: [&str; 2] = ["views/layouts/base.html", "public/css/style.css"];
/// 스팸 방지 입력란(이슈 #122). 테마가 대체할 수 없고, 아래 화면을 바꾸면 반드시 include 해야 한다
const ANTISPAM: &str = "_antispam.html";
const ANTISPAM_FORMS: [&str; 3] = ["auth/register.html", "board/show.html", "board/write.html"];

/// 주석을 뺀 템플릿에 `{% include "_antispam.html" %}` 태그가 있는지
fn includes_antispam(src: &str) -> bool {
    let mut code = String::new();
    let mut rest = src;
    while let Some((before, after)) = rest.split_once("{#") {
        code.push_str(before);
        rest = after.split_once("#}").map_or("", |(_, tail)| tail);
    }
    code.push_str(rest);
    code.split("{%").skip(1).any(|tag| {
        let tag = tag.split("%}").next().unwrap_or("");
        let tag = tag.trim_start_matches(['-', '+']).trim_start();
        tag.starts_with("include")
            && (tag.contains(&format!("\"{ANTISPAM}\"")) || tag.contains(&format!("'{ANTISPAM}'")))
    })
}

/// 검증을 통과한 ZIP 내용. 경로는 `views/`·`public/` 접두사를 뗀 상대 경로.
#[derive(Debug, Default)]
pub struct ThemeFiles {
    pub views: Vec<(String, Vec<u8>)>,
    pub public: Vec<(String, Vec<u8>)>,
}

fn bad_path(name: &str) -> bool {
    name.is_empty()
        || name.contains('\\')
        || name.contains('\0')
        // 윈도우에서 `C:` 는 드라이브, `a:b` 는 대체 스트림이다
        || (cfg!(windows) && name.contains(':'))
        || name.starts_with('/')
        || name
            .split('/')
            .any(|s| s == ".." || s == "." || s.is_empty())
}

/// ZIP 을 메모리에서 검증한다. 디스크에는 아무것도 쓰지 않는다. 실패하면 사용자에게 보일 한국어 메시지.
pub fn validate_zip(bytes: &[u8]) -> Result<ThemeFiles, String> {
    if bytes.is_empty() || bytes.len() > MAX_ZIP_BYTES {
        return Err(format!(
            "테마 ZIP 은 {}MB 이하만 올릴 수 있습니다.",
            MAX_ZIP_BYTES >> 20
        ));
    }
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(bytes))
        .map_err(|_| "올바른 ZIP 파일이 아닙니다.".to_string())?;
    if zip.len() > MAX_ENTRIES {
        return Err(format!("ZIP 항목은 {MAX_ENTRIES}개 이하여야 합니다."));
    }

    let mut files = ThemeFiles::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut total: u64 = 0;
    for i in 0..zip.len() {
        let mut entry = zip
            .by_index(i)
            .map_err(|_| "ZIP 항목을 읽을 수 없습니다(암호화·손상).".to_string())?;
        let raw = entry
            .name()
            .map_err(|_| "ZIP 항목 이름을 읽을 수 없습니다.".to_string())?
            .into_owned();
        let is_dir = raw.ends_with('/');
        let name = raw.trim_end_matches('/').to_string();
        if bad_path(&name) {
            return Err(format!("허용되지 않는 경로입니다: {raw}"));
        }
        if is_dir {
            continue;
        }
        // 심볼릭 링크 거부
        if entry.unix_mode().is_some_and(|m| m & 0o170000 == 0o120000) {
            return Err(format!("심볼릭 링크는 허용되지 않습니다: {raw}"));
        }
        // 관리자 템플릿은 테마가 대체할 수 없다(서빙되지 않음)
        if name.starts_with("views/admin/") || name == "views/layouts/admin.html" {
            return Err(format!(
                "관리자 템플릿은 테마에 포함할 수 없습니다(적용되지 않음): {raw}"
            ));
        }
        // 대소문자를 구분하지 않는 파일시스템에서도 덮어쓰지 못하게 소문자로 비교한다
        if name.to_lowercase() == format!("views/{ANTISPAM}") {
            return Err(format!(
                "스팸 방지 입력란은 테마가 대체할 수 없습니다: {raw}"
            ));
        }
        // 대소문자만 다른 이름도 중복으로 본다(대소문자 구분 없는 파일시스템 대비)
        if !seen.insert(name.to_lowercase()) {
            return Err(format!("중복된 파일입니다: {raw}"));
        }
        let (root, rel) = name.split_once('/').unwrap_or((name.as_str(), ""));
        // 확장자는 소문자만 허용(템플릿 조회가 정확히 일치해야 한다). `.html` 처럼 이름 없는 숨김 파일도 거부
        let file_name = rel.rsplit('/').next().unwrap_or("");
        if file_name.starts_with('.') {
            return Err(format!("숨김 파일은 허용되지 않습니다: {raw}"));
        }
        let ext = rel.rsplit_once('.').map(|(_, e)| e).unwrap_or_default();
        let is_view = match root {
            "views" if !rel.is_empty() && ext == "html" => true,
            "public" if !rel.is_empty() && PUBLIC_EXTS.contains(&ext) => false,
            _ => return Err(format!("허용되지 않는 파일입니다: {raw}")),
        };
        // 선언 크기를 믿지 않고 실제로 읽은 바이트를 센다(압축 폭탄 방어)
        let mut buf = Vec::new();
        (&mut entry)
            .take(MAX_ENTRY_BYTES + 1)
            .read_to_end(&mut buf)
            .map_err(|_| format!("파일을 풀 수 없습니다: {raw}"))?;
        if buf.len() as u64 > MAX_ENTRY_BYTES {
            return Err(format!(
                "파일은 {}MB 이하여야 합니다: {raw}",
                MAX_ENTRY_BYTES >> 20
            ));
        }
        total += buf.len() as u64;
        if total > MAX_TOTAL_BYTES {
            return Err(format!(
                "압축을 푼 전체 크기는 {}MB 이하여야 합니다.",
                MAX_TOTAL_BYTES >> 20
            ));
        }
        if is_view
            && ANTISPAM_FORMS.contains(&rel.to_lowercase().as_str())
            && !includes_antispam(&String::from_utf8_lossy(&buf))
        {
            return Err(format!(
                "{raw} 의 폼 안에 {{% include \"{ANTISPAM}\" %}} 가 필요합니다(스팸 방지)."
            ));
        }
        let rel = rel.to_string();
        if is_view {
            files.views.push((rel, buf));
        } else {
            files.public.push((rel, buf));
        }
    }

    for req in REQUIRED {
        if !seen.contains(req) {
            return Err(format!("필수 파일이 없습니다: {req}"));
        }
    }

    // 모든 템플릿은 MiniJinja 컴파일을 통과해야 한다
    let mut env = minijinja::Environment::new();
    for (name, data) in &files.views {
        let src = std::str::from_utf8(data)
            .map_err(|_| format!("UTF-8 이 아닌 템플릿입니다: views/{name}"))?
            .to_owned();
        env.add_template_owned(name.clone(), src)
            .map_err(|e| format!("템플릿 문법 오류 views/{name}: {e}"))?;
    }
    Ok(files)
}

/// 디스크 경로에 쓰는 slug 방어(호출자 검증과 별개로 fail-closed).
fn safe_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= 40
        && slug
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

#[derive(Debug, PartialEq, Eq)]
pub enum Install {
    Created(ThemeId),
    SlugTaken,
}

#[derive(Debug)]
pub enum InstallError {
    InvalidSlug,
    Io(std::io::Error),
    Db(sqlx::Error),
}

impl std::fmt::Display for InstallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSlug => write!(f, "올바르지 않은 slug"),
            Self::Io(e) => write!(f, "파일 저장 실패: {e}"),
            Self::Db(e) => write!(f, "DB 오류: {e}"),
        }
    }
}

impl std::error::Error for InstallError {}

impl From<std::io::Error> for InstallError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl From<sqlx::Error> for InstallError {
    fn from(e: sqlx::Error) -> Self {
        Self::Db(e)
    }
}

fn write_all(root: &Path, files: &[(String, Vec<u8>)]) -> std::io::Result<()> {
    for (rel, data) in files {
        let path = root.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, data)?;
    }
    Ok(())
}

fn views_dir(slug: &str) -> PathBuf {
    Path::new(THEME_DIR).join(slug).join("views")
}

fn remove_dirs(slug: &str) {
    for dir in [
        Path::new(THEME_DIR).join(slug),
        Path::new(THEME_ASSET_DIR).join(slug),
    ] {
        if let Err(e) = std::fs::remove_dir_all(&dir) {
            if e.kind() != std::io::ErrorKind::NotFound {
                tracing::warn!(dir = %dir.display(), error = %e, "테마 디렉터리 삭제 실패");
            }
        }
    }
}

/// 임시 디렉터리에 쓰고 DB 행(비활성)을 넣은 뒤 rename 으로 확정한다.
/// slug 중복이면 `SlugTaken`, 디스크에 잔여물을 남기지 않는다.
pub async fn install(
    pool: &DbPool,
    slug: &str,
    name: &str,
    version: &str,
    hash: &str,
    size: i32,
    files: &ThemeFiles,
) -> Result<Install, InstallError> {
    if !safe_slug(slug) {
        return Err(InstallError::InvalidSlug);
    }
    let tag = format!(".tmp-{}", uuid::Uuid::new_v4().simple());
    let tmp_views = Path::new(THEME_DIR).join(&tag);
    let tmp_assets = Path::new(THEME_ASSET_DIR).join(&tag);
    let cleanup_tmp = || {
        let _ = std::fs::remove_dir_all(&tmp_views);
        let _ = std::fs::remove_dir_all(&tmp_assets);
    };

    let staged = std::fs::create_dir_all(&tmp_views)
        .and_then(|_| std::fs::create_dir_all(&tmp_assets))
        .and_then(|_| write_all(&tmp_views.join("views"), &files.views))
        .and_then(|_| write_all(&tmp_assets, &files.public));
    if let Err(e) = staged {
        cleanup_tmp();
        return Err(e.into());
    }

    let res = crate::framework::dialect::insert_id(
        "INSERT INTO themes (slug, name, version, builtin, active, hash, size) \
         VALUES (?, ?, ?, FALSE, FALSE, ?, ?)",
    )
    .bind(slug)
    .bind(name)
    .bind(version)
    .bind(hash)
    .bind(size)
    .fetch(pool)
    .await;
    let id = match res {
        Ok(r) => r as ThemeId,
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => {
            cleanup_tmp();
            return Ok(Install::SlugTaken);
        }
        Err(e) => {
            cleanup_tmp();
            return Err(e.into());
        }
    };

    // 행이 없는 slug 의 옛 잔여물이 있으면 치우고 확정한다
    remove_dirs(slug);
    let moved = std::fs::rename(&tmp_views, Path::new(THEME_DIR).join(slug))
        .and_then(|_| std::fs::rename(&tmp_assets, Path::new(THEME_ASSET_DIR).join(slug)));
    if let Err(e) = moved {
        cleanup_tmp();
        remove_dirs(slug);
        let _ = crate::framework::dialect::query("DELETE FROM themes WHERE id = ?")
            .bind(id)
            .execute(pool)
            .await;
        return Err(e.into());
    }
    Ok(Install::Created(id))
}

pub async fn list(pool: &DbPool) -> Result<Vec<Theme>, sqlx::Error> {
    crate::framework::dialect::query_as("SELECT * FROM themes ORDER BY builtin DESC, id ASC")
        .fetch_all(pool)
        .await
}

pub async fn find(pool: &DbPool, id: ThemeId) -> Result<Option<Theme>, sqlx::Error> {
    crate::framework::dialect::query_as("SELECT * FROM themes WHERE id = ?")
        .bind(id)
        .fetch_optional(pool)
        .await
}

/// 활성 테마를 바꾼다(항상 정확히 1개). 행이 없으면 `false`. 커밋 후 오버레이에 반영한다.
pub async fn activate(pool: &DbPool, id: ThemeId) -> Result<bool, sqlx::Error> {
    let mut tx = crate::framework::dialect::begin_write(pool).await?;
    // 대상 행을 잠가 동시 삭제와의 경합을 막는다(없으면 롤백되어 변경 없음)
    let locked: Option<ThemeId> = crate::framework::dialect::query_scalar(concat!(
        "SELECT id FROM themes WHERE id = ?",
        for_update!()
    ))
    .bind(id)
    .fetch_optional(&mut *tx)
    .await?;
    if locked.is_none() {
        return Ok(false);
    }
    crate::framework::dialect::query("UPDATE themes SET active = FALSE")
        .execute(&mut *tx)
        .await?;
    let r = crate::framework::dialect::query("UPDATE themes SET active = TRUE WHERE id = ?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    if r.rows_affected() == 0 {
        // 활성 테마가 0개가 되지 않도록 커밋하지 않는다
        return Ok(false);
    }
    tx.commit().await?;
    // 커밋 뒤 적용 실패는 활성화 실패가 아니다(DB 가 기준). 5초 동기화가 다시 적용한다
    if let Err(e) = apply_active(pool).await {
        tracing::warn!(error = %e, "테마 활성화 후 즉시 적용 실패: 동기화에서 재시도");
    }
    Ok(true)
}

#[derive(Debug, PartialEq, Eq)]
pub enum DeleteOutcome {
    Deleted,
    Active,
    Builtin,
    NotFound,
}

/// 내장·활성 테마는 지울 수 없다. 삭제하면 두 디렉터리도 지운다.
pub async fn delete(pool: &DbPool, id: ThemeId) -> Result<DeleteOutcome, sqlx::Error> {
    let Some(t) = find(pool, id).await? else {
        return Ok(DeleteOutcome::NotFound);
    };
    if t.builtin {
        return Ok(DeleteOutcome::Builtin);
    }
    if t.active {
        return Ok(DeleteOutcome::Active);
    }
    // active 조건을 걸어 활성화와의 경합에서도 활성 행이 지워지지 않게 한다
    let r = crate::framework::dialect::query(
        "DELETE FROM themes WHERE id = ? AND builtin = FALSE AND active = FALSE",
    )
    .bind(id)
    .execute(pool)
    .await?;
    if r.rows_affected() == 0 {
        return Ok(DeleteOutcome::Active);
    }
    if safe_slug(&t.slug) {
        remove_dirs(&t.slug);
    }
    Ok(DeleteOutcome::Deleted)
}

/// DB 의 활성 행을 읽어 오버레이를 설정한다. 문제가 있으면 경고 로그 후 기본(오버레이 없음)으로 폴백한다.
pub async fn apply_active(pool: &DbPool) -> Result<(), sqlx::Error> {
    let active: Option<Theme> =
        crate::framework::dialect::query_as("SELECT * FROM themes WHERE active = TRUE LIMIT 1")
            .fetch_optional(pool)
            .await?;
    let Some(t) = active else {
        tracing::warn!("활성 테마 행이 없어 기본 테마로 폴백");
        set_overlay(None);
        return Ok(());
    };
    if t.slug == "default" {
        set_overlay(None);
    } else if !safe_slug(&t.slug) {
        tracing::warn!(slug = %t.slug, "올바르지 않은 테마 slug, 기본 테마로 폴백");
        set_overlay(None);
    } else if t.builtin {
        set_overlay(Some(ThemeOverlay {
            views_dir: None,
            embedded_prefix: Some(format!("themes/{}/", t.slug)),
            asset_base: format!("/public/themes/{}", t.slug),
            rev: String::new(),
        }));
    } else {
        let dir = views_dir(&t.slug);
        if dir.is_dir() {
            set_overlay(Some(ThemeOverlay {
                views_dir: Some(dir),
                embedded_prefix: None,
                asset_base: format!("/public/uploads/themes/{}", t.slug),
                rev: t.hash.chars().take(16).collect(),
            }));
        } else {
            tracing::warn!(slug = %t.slug, dir = %dir.display(), "테마 디렉터리가 없어 기본 테마로 폴백");
            set_overlay(None);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    const BASE: &str = "<html>{% block c %}{% endblock %}</html>";

    fn build(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (name, data) in entries {
            w.start_file(*name, SimpleFileOptions::default()).unwrap();
            w.write_all(data).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn minimal<'a>() -> Vec<(&'a str, &'a [u8])> {
        vec![
            ("views/layouts/base.html", BASE.as_bytes()),
            ("public/css/style.css", b"body{}"),
        ]
    }

    fn with<'a>(extra: (&'a str, &'a [u8])) -> Vec<(&'a str, &'a [u8])> {
        let mut v = minimal();
        v.push(extra);
        v
    }

    #[test]
    fn minimal_zip_is_valid() {
        let f = validate_zip(&build(&minimal())).unwrap();
        assert_eq!(f.views[0].0, "layouts/base.html");
        assert_eq!(f.public[0].0, "css/style.css");
    }

    #[test]
    fn form_templates_must_include_antispam() {
        let ok: [&str; 2] = [
            "<form>{% include \"_antispam.html\" %}</form>",
            "<form>{%- include '_antispam.html' -%}</form>",
        ];
        let bad: [&str; 3] = [
            "<form></form>",
            "<form>{# {% include \"_antispam.html\" %} #}</form>",
            "<form>_antispam.html</form>",
        ];
        for name in [
            "views/auth/register.html",
            "views/board/show.html",
            "views/board/write.html",
            "views/Board/Write.html",
        ] {
            for src in ok {
                assert!(
                    validate_zip(&build(&with((name, src.as_bytes())))).is_ok(),
                    "{name} {src}"
                );
            }
            for src in bad {
                let e = validate_zip(&build(&with((name, src.as_bytes())))).unwrap_err();
                assert!(e.contains("_antispam.html"), "{name} {src}: {e}");
            }
        }
        // 폼이 없는 화면은 대상이 아니다
        assert!(validate_zip(&build(&with(("views/home/index.html", b"<p></p>")))).is_ok());
    }

    #[test]
    fn antispam_partial_cannot_be_replaced() {
        assert!(validate_zip(&build(&with(("views/_antispam.html", b"")))).is_err());
    }

    #[test]
    fn optional_thumbnail_and_fonts_allowed() {
        let mut v = minimal();
        v.push(("public/thumbnail.png", b"x"));
        v.push(("public/fonts/a.woff2", b"x"));
        v.push(("views/home/index.html", b"<p>{{ 1 }}</p>"));
        assert!(validate_zip(&build(&v)).is_ok());
    }

    #[test]
    fn rejects_admin_templates() {
        for bad in ["views/admin/x.html", "views/layouts/admin.html"] {
            let e = validate_zip(&build(&with((bad, b"x")))).unwrap_err();
            assert!(e.contains("관리자"), "{bad}: {e}");
        }
    }

    #[test]
    fn rejects_uppercase_extensions() {
        for bad in [
            ("views/home/index.HTML", &b"x"[..]),
            ("views/home/index.Html", b"x"),
            ("public/css/extra.CSS", b"x"),
            ("public/img/a.PNG", b"x"),
        ] {
            assert!(
                validate_zip(&build(&with(bad))).is_err(),
                "{} 허용됨",
                bad.0
            );
        }
    }

    #[test]
    fn rejects_hidden_and_empty_stem_names() {
        for bad in [
            "views/.html",
            "views/home/.html",
            "public/.css",
            "public/css/.hidden.css",
        ] {
            assert!(
                validate_zip(&build(&with((bad, b"x")))).is_err(),
                "{bad} 허용됨"
            );
        }
    }

    #[test]
    fn rejects_case_insensitive_duplicates() {
        let mut v = minimal();
        v.push(("views/home/index.html", b"a"));
        v.push(("views/home/Index.html", b"b"));
        assert!(validate_zip(&build(&v)).is_err());
        let mut v = minimal();
        v.push(("public/css/Style.css", b"b"));
        assert!(validate_zip(&build(&v)).is_err());
    }

    #[test]
    fn rejects_zip_slip_and_bad_paths() {
        for bad in [
            "../evil.html",
            "/abs.html",
            "views\\x.html",
            "views/../x.html",
        ] {
            assert!(
                validate_zip(&build(&with((bad, b"x")))).is_err(),
                "{bad} 허용됨"
            );
        }
    }

    #[test]
    fn drive_letter_path_is_bad_only_on_windows() {
        // 윈도우의 Path::join 은 드라이브가 붙은 경로를 만나면 앞 경로를 버린다
        assert_eq!(bad_path("public/C:/evil.css"), cfg!(windows));
    }

    #[test]
    fn rejects_missing_required_files() {
        let no_base = [("public/css/style.css", &b"x"[..])];
        assert!(validate_zip(&build(&no_base)).is_err());
        let no_css = [("views/layouts/base.html", BASE.as_bytes())];
        assert!(validate_zip(&build(&no_css)).is_err());
    }

    #[test]
    fn rejects_disallowed_extensions() {
        for bad in [
            "views/x.php",
            "public/a.js",
            "public/a.svg",
            "public/a",
            "x.html",
        ] {
            assert!(
                validate_zip(&build(&with((bad, b"x")))).is_err(),
                "{bad} 허용됨"
            );
        }
    }

    #[test]
    fn rejects_template_syntax_error() {
        let r = validate_zip(&build(&with(("views/x.html", b"{% if %}"))));
        assert!(r.unwrap_err().contains("문법"));
    }

    #[test]
    fn rejects_too_many_entries() {
        let names: Vec<String> = (0..199).map(|i| format!("public/img/{i}.png")).collect();
        let mut v = minimal();
        for n in &names {
            v.push((n.as_str(), b"x"));
        }
        assert_eq!(v.len(), 201);
        assert!(validate_zip(&build(&v)).is_err());
        v.pop();
        v.pop();
        assert!(validate_zip(&build(&v)).is_ok());
    }

    #[test]
    fn rejects_oversize_entry_and_total() {
        let big = vec![b'a'; (MAX_ENTRY_BYTES + 1) as usize];
        assert!(validate_zip(&build(&with(("public/big.css", &big)))).is_err());
        // 엔트리당 한도 이내여도 합계 10MB 초과면 거부
        let part = vec![b'a'; MAX_ENTRY_BYTES as usize];
        let names: Vec<String> = (0..6).map(|i| format!("public/p{i}.css")).collect();
        let mut v = minimal();
        for n in &names {
            v.push((n.as_str(), &part));
        }
        assert!(validate_zip(&build(&v)).is_err());
    }

    #[test]
    fn rejects_garbage_and_empty() {
        assert!(validate_zip(b"").is_err());
        assert!(validate_zip(b"not a zip").is_err());
    }

    #[test]
    fn rejects_symlink_entry() {
        let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        for (n, d) in minimal() {
            w.start_file(n, SimpleFileOptions::default()).unwrap();
            w.write_all(d).unwrap();
        }
        w.add_symlink(
            "public/link.css",
            "/etc/passwd",
            SimpleFileOptions::default(),
        )
        .unwrap();
        let bytes = w.finish().unwrap().into_inner();
        assert!(validate_zip(&bytes).is_err());
    }
}
