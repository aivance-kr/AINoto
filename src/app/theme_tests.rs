//! 테마 업로드·활성화·폴백 통합 테스트 (이슈 #116). DB 필요: login_tests.rs 와 같은 환경.
//! 오버레이는 프로세스 전역이라 테마 테스트는 `with_app_exclusive`(쓰기 락)로 다른 앱 테스트와 겹치지 않게 하고, 끝에서 항상 기본으로 되돌린다.

use crate::app::login_tests::{add_user, with_app_exclusive as with_app, Client, Res};
use crate::app::services::theme::{self as svc, THEME_ASSET_DIR, THEME_DIR};
use crate::framework::db::DbPool;
use aileno::theme::set_overlay;
use std::io::Write;
use std::path::Path;
use zip::write::SimpleFileOptions;

const PW: &str = "password123";
const MARKER: &str = "THEME-MARKER";
const BASE: &str = "<html><head>{% block title %}{% endblock %}{% block head %}{% endblock %}</head>\
<body>THEME-MARKER{% block nav %}{% endblock %}{% block content %}{% endblock %}{% block scripts %}{% endblock %}</body></html>";

/// 종료(패닉 포함) 시 오버레이 복원 및 디스크 정리. 쓰기 락을 쥔 본문 안에서 만든다.
struct Guard {
    slugs: Vec<&'static str>,
}

impl Drop for Guard {
    fn drop(&mut self) {
        set_overlay(None);
        let _ = std::fs::remove_file(Path::new(THEME_DIR).join("evil.html"));
        let _ = std::fs::remove_file(Path::new(THEME_ASSET_DIR).join("evil.html"));
        for s in &self.slugs {
            let _ = std::fs::remove_dir_all(Path::new(THEME_DIR).join(s));
            let _ = std::fs::remove_dir_all(Path::new(THEME_ASSET_DIR).join(s));
        }
        let _ = std::fs::remove_dir(THEME_DIR);
        let _ = std::fs::remove_dir(THEME_ASSET_DIR);
    }
}

fn guard(slugs: &[&'static str]) -> Guard {
    let g = Guard {
        slugs: slugs.to_vec(),
    };
    set_overlay(None);
    // 이전 실패 실행의 잔여물 제거
    let _ = std::fs::remove_file(Path::new(THEME_DIR).join("evil.html"));
    for s in &g.slugs {
        let _ = std::fs::remove_dir_all(Path::new(THEME_DIR).join(s));
        let _ = std::fs::remove_dir_all(Path::new(THEME_ASSET_DIR).join(s));
    }
    g
}

fn build(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut w = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in entries {
        w.start_file(*name, SimpleFileOptions::default()).unwrap();
        w.write_all(data).unwrap();
    }
    w.finish().unwrap().into_inner()
}

fn good_zip() -> Vec<u8> {
    build(&[
        ("views/layouts/base.html", BASE.as_bytes()),
        ("public/css/style.css", b"body{}"),
    ])
}

async fn login_admin(c: &mut Client, pool: &DbPool) {
    let id = add_user(pool, "root@test.dev", "active").await;
    crate::framework::dialect::query("UPDATE users SET role = 'admin' WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    let r = c
        .post(
            "/admin/login",
            &[("email", "root@test.dev"), ("password", PW)],
        )
        .await;
    assert_eq!(r.location(), Some("/admin"));
}

async fn count(pool: &DbPool, sql: &str) -> i64 {
    crate::framework::dialect::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(pool)
        .await
        .unwrap()
}

async fn upload(c: &mut Client, slug: &str, zip: &[u8]) -> Res {
    c.post_multipart(
        "/admin/themes",
        &[("slug", slug), ("name", "테스트"), ("version", "1.0.0")],
        &[("file", "t.zip", "application/zip", zip)],
        false,
    )
    .await
}

/// 업로드가 검증 단계에서 거부됐음을 확인한다(CSRF 실패 등으로 vacuous 통과 방지): 리다이렉트 + 에러 플래시.
async fn assert_rejected(c: &mut Client, r: Res, msg: &str) {
    assert!(r.status.is_redirection(), "{} {}", r.status, r.body);
    let page = c.get("/admin/themes/new").await;
    assert!(
        page.body.contains(msg),
        "기대 메시지 '{msg}' 없음: {}",
        page.body
    );
}

async fn theme_id(pool: &DbPool, slug: &str) -> crate::app::models::theme::ThemeId {
    crate::framework::dialect::query_scalar("SELECT id FROM themes WHERE slug = ?")
        .bind(slug)
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn guest_cannot_reach_theme_admin() {
    with_app(|mut c, pool| async move {
        let _g = guard(&[]);
        for p in ["/admin/themes", "/admin/themes/new"] {
            assert_eq!(c.get(p).await.location(), Some("/admin/login"), "{p}");
        }
        let r = c.post("/admin/themes/1/activate", &[]).await;
        assert_eq!(r.location(), Some("/admin/login"));
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM themes WHERE active = TRUE").await,
            1
        );
    })
    .await;
}

#[tokio::test]
async fn upload_installs_inactive_theme_and_activation_changes_layout() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-upload"]);
        login_admin(&mut c, &pool).await;
        upload(&mut c, "t-upload", &good_zip()).await;
        let (active, builtin): (bool, bool) = crate::framework::dialect::query_as(
            "SELECT active, builtin FROM themes WHERE slug = 't-upload'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(!active && !builtin, "업로드는 비활성");
        assert!(Path::new("storage/themes/t-upload/views/layouts/base.html").is_file());
        assert!(Path::new("public/uploads/themes/t-upload/css/style.css").is_file());
        assert!(!c.get("/").await.body.contains(MARKER));

        let id = theme_id(&pool, "t-upload").await;
        let r = c.post(&format!("/admin/themes/{id}/activate"), &[]).await;
        assert_eq!(r.location(), Some("/admin/themes"));
        let home = c.get("/").await;
        assert_eq!(home.status, 200, "{}", home.body);
        assert!(home.body.contains(MARKER), "{}", home.body);

        let did = theme_id(&pool, "default").await;
        c.post(&format!("/admin/themes/{did}/activate"), &[]).await;
        let home = c.get("/").await;
        assert_eq!(home.status, 200);
        assert!(!home.body.contains(MARKER));
    })
    .await;
}

#[tokio::test]
async fn partial_theme_falls_back_for_other_pages() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-partial"]);
        login_admin(&mut c, &pool).await;
        crate::framework::dialect::query("INSERT INTO boards (slug, name) VALUES ('free', '자유')")
            .execute(&pool)
            .await
            .unwrap();
        upload(&mut c, "t-partial", &good_zip()).await;
        let id = theme_id(&pool, "t-partial").await;
        c.post(&format!("/admin/themes/{id}/activate"), &[]).await;
        let r = c.get("/b/free").await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(r.body.contains(MARKER), "base 는 테마");
        assert!(
            r.body.contains("자유"),
            "게시판 본문은 기본 템플릿 폴백: {}",
            r.body
        );
    })
    .await;
}

#[tokio::test]
async fn invalid_zip_leaves_nothing_behind() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["evil", "t-bad"]);
        login_admin(&mut c, &pool).await;
        let before = count(&pool, "SELECT COUNT(*) FROM themes").await;
        let slip = build(&[
            ("views/layouts/base.html", BASE.as_bytes()),
            ("public/css/style.css", b"body{}"),
            ("views/../../evil.html", b"x"),
        ]);
        let r = upload(&mut c, "evil", &slip).await;
        assert_rejected(&mut c, r, "허용되지 않는 경로입니다").await;
        let missing = build(&[("views/layouts/base.html", BASE.as_bytes())]);
        let r = upload(&mut c, "t-bad", &missing).await;
        assert_rejected(&mut c, r, "필수 파일이 없습니다").await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM themes").await, before);
        for s in ["evil", "t-bad"] {
            assert!(!Path::new(THEME_DIR).join(s).exists(), "{s}");
            assert!(!Path::new(THEME_ASSET_DIR).join(s).exists(), "{s}");
        }
        assert!(!Path::new(THEME_DIR).join("evil.html").exists());
        assert!(!Path::new(THEME_ASSET_DIR).join("evil.html").exists());
    })
    .await;
}

#[tokio::test]
async fn duplicate_slug_and_reserved_slug_rejected() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-dup"]);
        login_admin(&mut c, &pool).await;
        upload(&mut c, "t-dup", &good_zip()).await;
        let before = count(&pool, "SELECT COUNT(*) FROM themes").await;
        let hash: String =
            crate::framework::dialect::query_scalar("SELECT hash FROM themes WHERE slug = 't-dup'")
                .fetch_one(&pool)
                .await
                .unwrap();
        let other = build(&[
            (
                "views/layouts/base.html",
                b"{% block content %}OTHER{% endblock %}",
            ),
            ("public/css/style.css", b"b{}"),
        ]);
        let r = upload(&mut c, "t-dup", &other).await;
        assert_rejected(&mut c, r, "이미 사용 중인 슬러그입니다").await;
        let r = upload(&mut c, "default", &good_zip()).await;
        assert_rejected(&mut c, r, "예약된 슬러그입니다").await;
        assert_eq!(count(&pool, "SELECT COUNT(*) FROM themes").await, before);
        let h2: String =
            crate::framework::dialect::query_scalar("SELECT hash FROM themes WHERE slug = 't-dup'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(hash, h2);
        let base = std::fs::read_to_string("storage/themes/t-dup/views/layouts/base.html").unwrap();
        assert_eq!(base, BASE, "첫 테마 파일 불변");
        assert!(!Path::new(THEME_DIR).join("default").exists());
    })
    .await;
}

#[tokio::test]
async fn cannot_delete_active_or_builtin() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-del"]);
        login_admin(&mut c, &pool).await;
        upload(&mut c, "t-del", &good_zip()).await;
        let id = theme_id(&pool, "t-del").await;
        c.post(&format!("/admin/themes/{id}/activate"), &[]).await;
        c.post(&format!("/admin/themes/{id}/delete"), &[]).await;
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM themes WHERE slug = 't-del'").await,
            1,
            "활성 삭제 불가"
        );
        let did = theme_id(&pool, "default").await;
        c.post(&format!("/admin/themes/{did}/delete"), &[]).await;
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM themes WHERE slug = 'default'").await,
            1,
            "내장 삭제 불가"
        );
        assert!(Path::new("storage/themes/t-del").is_dir());
        // 비활성이 되면 삭제된다
        c.post(&format!("/admin/themes/{did}/activate"), &[]).await;
        c.post(&format!("/admin/themes/{id}/delete"), &[]).await;
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM themes WHERE slug = 't-del'").await,
            0
        );
        assert!(!Path::new("storage/themes/t-del").exists());
    })
    .await;
}

#[tokio::test]
async fn missing_theme_dir_falls_back_to_default() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-gone"]);
        login_admin(&mut c, &pool).await;
        upload(&mut c, "t-gone", &good_zip()).await;
        let id = theme_id(&pool, "t-gone").await;
        c.post(&format!("/admin/themes/{id}/activate"), &[]).await;
        assert!(c.get("/").await.body.contains(MARKER));
        std::fs::remove_dir_all("storage/themes/t-gone").unwrap();
        svc::apply_active(&pool).await.unwrap();
        let home = c.get("/").await;
        assert_eq!(home.status, 200, "{}", home.body);
        assert!(!home.body.contains(MARKER));
    })
    .await;
}

#[tokio::test]
async fn admin_pages_ignore_theme_overlay() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-admin"]);
        login_admin(&mut c, &pool).await;
        upload(&mut c, "t-admin", &good_zip()).await;
        let id = theme_id(&pool, "t-admin").await;
        c.post(&format!("/admin/themes/{id}/activate"), &[]).await;
        assert!(c.get("/").await.body.contains(MARKER));
        let admin = c.get("/admin").await;
        assert_eq!(admin.status, 200, "{}", admin.body);
        assert!(!admin.body.contains(MARKER));
        // 관리자 레이아웃은 공개 레이아웃을 상속하지 않으므로 파비콘 링크를 따로 확인한다
        assert!(admin.body.contains(r#"href="/public/favicon.svg""#));
        assert!(admin.body.contains(r#"href="/public/favicon.ico""#));
        assert_eq!(c.get("/public/favicon.svg").await.status, 200);
        assert_eq!(c.get("/public/favicon.ico").await.status, 200);
        let list = c.get("/admin/themes").await;
        assert_eq!(list.status, 200);
        assert!(!list.body.contains(MARKER));
    })
    .await;
}

/// (서비스 레벨) 없는 id 는 거부하고 기존 활성을 유지, 존재하는 id 는 정확히 1개만 활성.
/// 전역 오버레이를 바꾸므로 다른 테마 테스트와 같이 쓰기 락 + 복원 가드 아래에서 실행한다.
#[tokio::test]
async fn activate_missing_id_keeps_current_active() {
    with_app(|_c, pool| async move {
        let _g = guard(&[]);
        assert!(!svc::activate(&pool, 999_999).await.unwrap());
        let active: Vec<(String,)> =
            crate::framework::dialect::query_as("SELECT slug FROM themes WHERE active = TRUE")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(active.len(), 1, "활성은 정확히 1행");
        let dark = svc::list(&pool)
            .await
            .unwrap()
            .into_iter()
            .find(|t| t.slug == "dark")
            .unwrap();
        assert!(svc::activate(&pool, dark.id).await.unwrap());
        assert_eq!(
            count(&pool, "SELECT COUNT(*) FROM themes WHERE active = TRUE").await,
            1
        );
    })
    .await;
}

const SAMPLES: [&str; 6] = ["dark", "violet", "spring", "plain", "dawn", "bbs"];

fn collect(dir: &Path, prefix: &str, out: &mut Vec<(String, Vec<u8>)>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let e = e.unwrap();
        let name = format!("{prefix}/{}", e.file_name().to_string_lossy());
        if e.file_type().unwrap().is_dir() {
            collect(&e.path(), &name, out);
        } else {
            out.push((name, std::fs::read(e.path()).unwrap()));
        }
    }
}

/// 샘플 테마의 views·public 디렉터리를 업로드 규격(`views/…`, `public/…`) ZIP 으로 묶는다.
fn sample_zip(slug: &str) -> Vec<u8> {
    let mut files = Vec::new();
    collect(&Path::new("views/themes").join(slug), "views", &mut files);
    collect(&Path::new("public/themes").join(slug), "public", &mut files);
    let entries: Vec<(&str, &[u8])> = files
        .iter()
        .map(|(n, d)| (n.as_str(), d.as_slice()))
        .collect();
    build(&entries)
}

/// 내장 샘플 3종은 업로드 검증(validate_zip: 경로·확장자·필수 파일·MiniJinja 컴파일)을 그대로 통과한다. DB·전역 상태 불필요.
#[test]
fn sample_theme_files_pass_zip_validation() {
    for slug in SAMPLES {
        let files = svc::validate_zip(&sample_zip(slug))
            .unwrap_or_else(|e| panic!("{slug} 샘플이 검증 실패: {e}"));
        assert!(files.views.iter().any(|(n, _)| n == "layouts/base.html"));
        assert!(files.public.iter().any(|(n, _)| n == "css/style.css"));
    }
}

/// 내장 샘플을 실제로 활성화하면 홈이 해당 테마로 렌더되고 CSS 가 text/css 로 서빙된다.
#[tokio::test]
async fn builtin_samples_render_and_serve_css() {
    // 내장 테마 뷰는 앱 리소스 등록이 있어야 조회된다(main 에서만 등록되므로 테스트에서도 등록)
    crate::resources::register();
    with_app(|mut c, pool| async move {
        let _g = guard(&[]);
        for slug in SAMPLES {
            let id = theme_id(&pool, slug).await;
            assert!(svc::activate(&pool, id).await.unwrap());
            let home = c.get("/").await;
            assert_eq!(home.status, 200, "{slug}: {}", home.body);
            let css_url = format!("/public/themes/{slug}/css/style.css");
            assert!(home.body.contains(&css_url), "{slug}: CSS 링크 없음");
            assert!(home.body.contains("id=\"main-content\""), "{slug}");
            assert!(home.body.contains("class=\"skip-link\""), "{slug}");
            let css = c.get(&css_url).await;
            assert_eq!(css.status, 200, "{slug}");
            assert!(
                css.content_type
                    .as_deref()
                    .is_some_and(|t| t.contains("text/css")),
                "{slug}: {:?}",
                css.content_type
            );
        }
        let id = theme_id(&pool, "default").await;
        assert!(svc::activate(&pool, id).await.unwrap());
        assert!(!c.get("/").await.body.contains("/public/themes/"));
    })
    .await;
}

/// 테마 계약 문서의 예제만으로 업로드·활성화·렌더가 된다(이슈 #77 완료 기준).
#[tokio::test]
async fn documented_example_theme_uploads_and_renders() {
    let (base, css) = crate::app::contract_tests::example_theme();
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-doc"]);
        login_admin(&mut c, &pool).await;
        let zip = build(&[
            ("views/layouts/base.html", base.as_bytes()),
            ("public/css/style.css", css.as_bytes()),
        ]);
        upload(&mut c, "t-doc", &zip).await;
        let id = theme_id(&pool, "t-doc").await;
        c.post(&format!("/admin/themes/{id}/activate"), &[]).await;
        // 렌더에 실패하면 기본 테마로 폴백하므로 테마 CSS 링크로 적용을 확인한다
        add_user(&pool, "m@test.dev", "active").await;
        let mut m = c.fresh();
        assert!(m.get("/login").await.body.contains("themes/t-doc"));
        m.post("/login", &[("email", "m@test.dev"), ("password", PW)])
            .await;
        let home = m.get("/").await;
        assert_eq!(home.status, 200);
        assert!(home
            .body
            .contains("/public/uploads/themes/t-doc/css/style.css"));
        assert!(home.body.contains("action=\"/logout\""), "로그인한 메뉴");
    })
    .await;
}

/// 컴파일은 통과하지만 렌더에서 실패하는 테마는 사이트를 죽이지 않고 기본 테마로 폴백한다.
#[tokio::test]
async fn render_failing_theme_falls_back_to_default() {
    with_app(|mut c, pool| async move {
        let _g = guard(&["t-badfn", "t-selfext", "t-missing"]);
        login_admin(&mut c, &pool).await;
        let cases = [
            ("t-badfn", "THEME-MARKER{{ no_such_fn() }}".to_string()),
            (
                "t-selfext",
                "THEME-MARKER{% extends \"layouts/base.html\" %}".to_string(),
            ),
            (
                "t-missing",
                "THEME-MARKER{% include \"nope.html\" %}".to_string(),
            ),
        ];
        for (slug, base) in cases {
            let zip = build(&[
                ("views/layouts/base.html", base.as_bytes()),
                ("public/css/style.css", b"body{}"),
            ]);
            upload(&mut c, slug, &zip).await;
            let id = theme_id(&pool, slug).await;
            c.post(&format!("/admin/themes/{id}/activate"), &[]).await;
            let home = c.get("/").await;
            assert_eq!(home.status, 200, "{slug}: {}", home.body);
            assert!(!home.body.contains(MARKER), "{slug}");
        }
    })
    .await;
}
