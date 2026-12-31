//! AINoto 웹 설치 프로그램 (이슈 #270). 앱 디렉터리(`.env` 가 놓일 곳)에서 실행한다.
//!
//! ```text
//! ainoto-install [--host 127.0.0.1] [--port 3000] [--container | --desktop]
//! ```
//!
//! `.env` 가 없을 때만 동작하며, 콘솔에 출력한 설치 코드를 입력해야 설치할 수 있다.
//! `--container` 는 Docker 이미지가 쓴다(`deploy/docker-entrypoint.sh`).
//! `--desktop` 은 AINoto Desk(`desktop/`)가 쓴다. 이 PC 에 맞는 값을 채우고 서버 용어는 묻지 않는다.
//! 순서: 입력 검증 → DB 연결 → 마이그레이션 → 기본 게시판·운영자 생성 → `.env` 작성 → 종료.

mod setup;

use aileno as framework;
#[allow(dead_code)]
#[path = "../../app/database/seeds/admin_seeder.rs"]
mod admin_seeder;

use axum::{
    extract::{Request, State},
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
    Router,
};
#[cfg(not(feature = "sqlite"))]
use framework::db::Db;
use framework::db::DbPool;
use minijinja::{context, Environment};
use setup::{Form, Setup};
use sqlx::migrate::Migrator;
#[cfg(not(feature = "sqlite"))]
use sqlx::pool::PoolOptions;
use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::{Mutex, Notify};

#[cfg(feature = "mysql")]
static MIGRATOR: Migrator = sqlx::migrate!("./migrations");
#[cfg(feature = "postgres")]
static MIGRATOR: Migrator = sqlx::migrate!("./migrations-postgres");
#[cfg(feature = "sqlite")]
static MIGRATOR: Migrator = sqlx::migrate!("./migrations-sqlite");

#[cfg(feature = "mysql")]
const DEFAULT_DB_PORT: &str = "3306";
#[cfg(feature = "postgres")]
const DEFAULT_DB_PORT: &str = "5432";
/// SQLite 는 서버가 없어 포트 대신 파일 경로를 받는다.
#[cfg(feature = "sqlite")]
const DEFAULT_DB_PORT: &str = "";
const DEFAULT_DB_PATH: &str = "storage/ainoto.db";
const DB_IS_FILE: bool = cfg!(feature = "sqlite");

struct Installer {
    code: String,
    env_path: PathBuf,
    /// 컨테이너 안에서 실행 중. 수신 주소를 고정하고, 설치가 끝나면 서버가 이어서 뜬다
    container: bool,
    /// AINoto Desk 가 실행했다. 설치가 끝나면 Desk 가 이 포트로 서버를 켠다
    desktop_port: Option<String>,
    /// 동시에 두 번 설치되지 않게 한다
    lock: Mutex<()>,
    done: Notify,
}

type Shared = Arc<Installer>;

fn page(template: &str, ctx: minijinja::Value) -> Result<Html<String>, minijinja::Error> {
    let mut env = Environment::new();
    env.add_template("layout.html", include_str!("layout.html"))?;
    env.add_template("intro.html", include_str!("intro.html"))?;
    env.add_template("form.html", include_str!("form.html"))?;
    env.add_template("done.html", include_str!("done.html"))?;
    Ok(Html(env.get_template(template)?.render(ctx)?))
}

fn respond(status: StatusCode, template: &str, ctx: minijinja::Value) -> Response {
    match page(template, ctx) {
        Ok(html) => (status, html).into_response(),
        Err(e) => (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()).into_response(),
    }
}

/// 비밀번호·키는 다시 채워 주지 않는다
fn form_page(app: &Installer, status: StatusCode, mut old: Form, errors: &[String]) -> Response {
    old.retain(|k, _| !["password", "key", "code"].iter().any(|s| k.contains(s)));
    respond(
        status,
        "form.html",
        context! { old, errors, container => app.container, desktop => app.desktop_port.is_some(), db_port => DEFAULT_DB_PORT, db_is_file => DB_IS_FILE },
    )
}

/// 묻지 않고 정하는 값. 컨테이너의 수신 주소는 이미지가, 밖에서 여는 주소·포트는 compose 가 맡는다.
/// Desk 는 서버를 이 PC 안에서만 켜고 수신 주소·포트를 환경변수로 다시 넘긴다.
fn fix_values(app: &Installer, form: &mut Form) {
    let fixed: &[(&str, &str)] = if app.container {
        &[("app_host", "0.0.0.0"), ("app_port", "3000")]
    } else if let Some(port) = &app.desktop_port {
        &[
            ("app_env", "desktop"),
            ("app_host", "127.0.0.1"),
            ("app_port", port),
            ("trust_proxy", ""),
            ("db_path", DEFAULT_DB_PATH),
        ]
    } else {
        &[]
    };
    form.extend(fixed.iter().map(|(k, v)| (k.to_string(), v.to_string())));
}

async fn intro() -> Response {
    respond(
        StatusCode::OK,
        "intro.html",
        context! { db_is_file => DB_IS_FILE },
    )
}

async fn show_form(State(app): State<Shared>) -> Response {
    let mut defaults: Form = [
        ("app_name", "AINoto"),
        ("app_env", "production"),
        ("app_host", "127.0.0.1"),
        ("app_port", "3000"),
        ("trust_proxy", "1"),
        ("db_host", "127.0.0.1"),
        ("db_port", DEFAULT_DB_PORT),
        ("db_name", "ainoto"),
        ("db_path", DEFAULT_DB_PATH),
        ("board_name", "자유게시판"),
        ("mail_driver", "brevo"),
        ("smtp_port", "587"),
        ("smtp_tls", "starttls"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    if let Some(port) = &app.desktop_port {
        defaults.insert("base_url".into(), format!("http://127.0.0.1:{port}"));
        defaults.insert("mail_driver".into(), String::new());
    }
    fix_values(&app, &mut defaults);
    form_page(&app, StatusCode::OK, defaults, &[])
}

async fn install(State(app): State<Shared>, axum::Form(mut form): axum::Form<Form>) -> Response {
    fix_values(&app, &mut form);
    let _guard = app.lock.lock().await;
    if app.env_path.symlink_metadata().is_ok() {
        return already_installed();
    }
    if form.get("code").map(|c| c.trim()) != Some(app.code.as_str()) {
        // 추측 시도를 늦춘다
        tokio::time::sleep(Duration::from_secs(1)).await;
        let place = if app.desktop_port.is_some() {
            "AINoto Desk 창에 표시된"
        } else {
            "서버 콘솔에 출력된"
        };
        let errors = [format!(
            "설치 코드가 맞지 않습니다. {place} 코드를 확인하세요"
        )];
        return form_page(&app, StatusCode::FORBIDDEN, form, &errors);
    }
    let setup = match setup::parse(&form, framework::dialect::URL_SCHEMES[0]) {
        Ok(s) => s,
        Err(errors) => return form_page(&app, StatusCode::BAD_REQUEST, form, &errors),
    };
    if let Err(e) = apply(&app.env_path, &setup).await {
        return form_page(&app, StatusCode::BAD_REQUEST, form, &[e]);
    }
    println!("✅ 설치 완료: {}", app.env_path.display());
    app.done.notify_one();
    let base_url = setup.env.iter().find(|(k, _)| *k == "APP_BASE_URL");
    respond(
        StatusCode::OK,
        "done.html",
        context! {
            base_url => base_url.map(|(_, v)| v.clone()),
            env_path => app.env_path.display().to_string(),
            auto_start => app.container || app.desktop_port.is_some(),
        },
    )
}

async fn apply(env_path: &Path, setup: &Setup) -> Result<(), String> {
    // DB 를 바꾼 뒤에야 파일을 못 쓴다는 걸 알게 되지 않도록 먼저 확인한다
    let probe = env_path.with_file_name(".env.install-check");
    std::fs::write(&probe, "")
        .and_then(|_| std::fs::remove_file(&probe))
        .map_err(|e| format!("이 디렉터리에 파일을 쓸 수 없습니다: {e}"))?;

    #[cfg(not(feature = "sqlite"))]
    let db: DbPool = PoolOptions::<Db>::new()
        .max_connections(2)
        .acquire_timeout(Duration::from_secs(10))
        .connect(&setup.database_url)
        .await
        .map_err(|e| format!("DB 연결 실패(DB 를 먼저 만들었는지 확인하세요): {e}"))?;
    // 파일과 상위 폴더를 소유자 전용 권한으로 만들어 준다
    #[cfg(feature = "sqlite")]
    let db: DbPool = framework::db::connect(&setup.database_url, 2)
        .await
        .map_err(|e| format!("DB 파일을 열 수 없습니다: {e}"))?;
    MIGRATOR
        .run(&db)
        .await
        .map_err(|e| format!("마이그레이션 실패: {e}"))?;
    // 운영자보다 먼저 만든다. 여기서 실패해도 같은 이메일로 다시 설치할 수 있다
    create_default_board(&db, &setup.board_name)
        .await
        .map_err(|e| format!("기본 게시판 생성 실패: {e}"))?;
    let created = admin_seeder::create(&db, &setup.admin_email, &setup.admin_password)
        .await
        .map_err(|e| format!("{e:?}"))?;
    db.close().await;
    if !created {
        return Err("이미 있는 이메일입니다. 다른 운영자 이메일을 입력하세요".into());
    }
    write_new(env_path, &setup::render_env(&setup.env)).map_err(|e| format!(".env 작성 실패: {e}"))
}

/// 게시판이 하나도 없을 때만 만든다. 스킨·권한은 DB 기본값(목록형, 읽기 전체, 쓰기 회원)을 쓴다.
async fn create_default_board(db: &DbPool, name: &str) -> Result<(), sqlx::Error> {
    let count: i64 = framework::dialect::query_scalar("SELECT COUNT(*) FROM boards")
        .fetch_one(db)
        .await?;
    if count == 0 {
        framework::dialect::query("INSERT INTO boards (slug, name) VALUES ('free', ?)")
            .bind(name)
            .execute(db)
            .await?;
    }
    Ok(())
}

/// 없을 때만 소유자 전용 권한으로 만든다. 쓰다 실패하면 지운다.
fn write_new(path: &Path, content: &str) -> std::io::Result<()> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(content.as_bytes())
        .and_then(|_| file.sync_all())
        .inspect_err(|_| {
            let _ = std::fs::remove_file(path);
        })
}

fn already_installed() -> Response {
    (
        StatusCode::NOT_FOUND,
        "이미 설치되었습니다. 인스톨러는 .env 가 있으면 동작하지 않습니다.",
    )
        .into_response()
}

/// `.env` 가 생긴 뒤에는 어떤 요청도 받지 않는다
async fn guard(State(app): State<Shared>, request: Request, next: Next) -> Response {
    if app.env_path.symlink_metadata().is_ok() {
        return already_installed();
    }
    let mut response = next.run(request).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response.headers_mut().insert(
        header::X_FRAME_OPTIONS,
        header::HeaderValue::from_static("DENY"),
    );
    response
}

fn router(app: Shared) -> Router {
    Router::new()
        .route("/", get(intro))
        .route("/setup", get(show_form).post(install))
        .fallback(|| async { Redirect::to("/") })
        // 설치 완료 화면은 핸들러가 .env 를 만든 뒤에 나가므로, 검사는 요청 진입 시점에만 한다
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

fn option(args: &[String], name: &str, default: &str) -> String {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map_or_else(|| default.to_string(), Clone::clone)
}

fn fail(msg: &str) -> ! {
    eprintln!("❌ {msg}");
    std::process::exit(1);
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::env::current_dir().unwrap_or_else(|e| fail(&format!("작업 디렉터리: {e}")));
    let env_path = dir.join(".env");
    if env_path.symlink_metadata().is_ok() {
        fail(&format!(
            "이미 {} 가 있습니다. 설정은 .env 와 운영자 사이트 설정에서 바꾸세요",
            env_path.display()
        ));
    }
    let host = option(&args, "--host", "127.0.0.1");
    let port = option(&args, "--port", "3000");
    let container = args.iter().any(|a| a == "--container");
    let desktop = args.iter().any(|a| a == "--desktop");
    if container && desktop {
        fail("--container 와 --desktop 은 함께 쓸 수 없습니다");
    }
    let code: String = setup::random::<8>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let listener = tokio::net::TcpListener::bind(format!("{host}:{port}"))
        .await
        .unwrap_or_else(|e| fail(&format!("{host}:{port} 바인딩 실패: {e}")));
    println!("AINoto 인스톨러: http://{host}:{port}");
    println!("  설정 파일 위치: {}", env_path.display());
    println!("  설치 코드: {code}");

    let app = Arc::new(Installer {
        code,
        env_path,
        container,
        desktop_port: desktop.then_some(port),
        lock: Mutex::new(()),
        done: Notify::new(),
    });
    let shutdown = app.clone();
    if let Err(e) = axum::serve(listener, router(app))
        .with_graceful_shutdown(async move { shutdown.done.notified().await })
        .await
    {
        fail(&format!("서버 오류: {e}"));
    }
    if container || desktop {
        println!("인스톨러를 종료합니다. 이어서 서버를 시작합니다");
    } else {
        println!("인스톨러를 종료합니다. 이제 ainoto 를 시작하세요: ainoto serve");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::{to_bytes, Body};
    use tower::ServiceExt;

    fn app(dir: &Path) -> Shared {
        Arc::new(Installer {
            code: "secret-code".into(),
            env_path: dir.join(".env"),
            container: false,
            desktop_port: None,
            lock: Mutex::new(()),
            done: Notify::new(),
        })
    }

    fn container_app(dir: &Path) -> Shared {
        let mut app = Arc::into_inner(app(dir)).unwrap();
        app.container = true;
        Arc::new(app)
    }

    fn desktop_app(dir: &Path) -> Shared {
        let mut app = Arc::into_inner(app(dir)).unwrap();
        app.desktop_port = Some("4100".into());
        Arc::new(app)
    }

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ainoto-install-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn call(app: Shared, method: &str, uri: &str, body: &str) -> (StatusCode, String) {
        let request = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(body.to_string()))
            .unwrap();
        let response = router(app).oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, String::from_utf8_lossy(&bytes).into_owned())
    }

    #[tokio::test]
    async fn intro_lists_values_and_where_to_change_them() {
        let dir = temp_dir();
        let (status, html) = call(app(&dir), "GET", "/", "").await;
        assert_eq!(status, StatusCode::OK);
        for text in ["데이터베이스", "운영자 계정", "메일", ".env", "사이트 설정"]
        {
            assert!(html.contains(text), "{text}");
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn wrong_code_is_rejected_without_echoing_passwords() {
        let dir = temp_dir();
        let body = "code=nope&db_password=hunter2hunter2&app_name=%3Cb%3E";
        let (status, html) = call(app(&dir), "POST", "/setup", body).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(!html.contains("hunter2hunter2"));
        assert!(!html.contains("<b>"), "입력값은 이스케이프한다");
        assert!(!dir.join(".env").exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn existing_env_disables_every_route() {
        let dir = temp_dir();
        std::fs::write(dir.join(".env"), "KEEP=1\n").unwrap();
        for (method, uri) in [("GET", "/"), ("GET", "/setup"), ("POST", "/setup")] {
            let (status, _) = call(app(&dir), method, uri, "code=secret-code").await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{method} {uri}");
        }
        assert_eq!(
            std::fs::read_to_string(dir.join(".env")).unwrap(),
            "KEEP=1\n"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 설치 직후 첫 화면이 비지 않게 게시판을 만들고, 기존 DB 로 다시 설치하면 더하지 않는다.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn install_creates_default_board_only_when_there_is_none() {
        let dir = temp_dir();
        let db_path = dir.join("ainoto.db");
        for (email, board) in [("a%40example.com", "Talk"), ("b%40example.com", "Other")] {
            let body = format!(
                "code=secret-code&app_name=Site&app_env=development&base_url=http://localhost:3000\
                 &app_host=127.0.0.1&app_port=3000&db_path={}&board_name={board}&admin_email={email}\
                 &admin_password=password1&admin_password_confirm=password1&mail_driver=",
                db_path.display()
            );
            let (status, html) = call(app(&dir), "POST", "/setup", &body).await;
            assert_eq!(status, StatusCode::OK, "{html}");
            std::fs::remove_file(dir.join(".env")).unwrap();
        }
        let db = framework::db::connect(&format!("sqlite://{}", db_path.display()), 1)
            .await
            .unwrap();
        let boards: Vec<(String, String)> =
            framework::dialect::query_as("SELECT slug, name FROM boards")
                .fetch_all(&db)
                .await
                .unwrap();
        assert_eq!(boards, [("free".to_string(), "Talk".to_string())]);
        db.close().await;
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 컨테이너 안에서 127.0.0.1 로 열면 밖에서 접속할 수 없다. 묻지 않고 고정한다.
    #[tokio::test]
    async fn container_form_fixes_the_listen_address() {
        let dir = temp_dir();
        let (_, html) = call(container_app(&dir), "GET", "/setup", "").await;
        assert!(html.contains(r#"<input type="hidden" name="app_host" value="0.0.0.0">"#));
        assert!(html.contains(r#"<input type="hidden" name="app_port" value="3000">"#));
        assert!(!html.contains("수신 주소"));
        // 오류로 폼을 다시 보여 줄 때도 유지한다
        let (_, html) = call(container_app(&dir), "POST", "/setup", "code=nope").await;
        assert!(html.contains(r#"name="app_host" value="0.0.0.0""#));

        let (_, html) = call(app(&dir), "GET", "/setup", "").await;
        assert!(html.contains("수신 주소"));
        assert!(html.contains(r#"name="app_host" value="127.0.0.1""#));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn container_done_page_does_not_ask_to_run_serve() {
        for (container, expected) in [(true, "자동으로 시작"), (false, "ainoto serve")] {
            let dir = temp_dir();
            let body = format!(
                "code=secret-code&app_name=Site&app_env=development&base_url=http://localhost:3000\
                 &app_host=127.0.0.1&app_port=3000&db_path={}&board_name=Talk&admin_email=a%40example.com\
                 &admin_password=password1&admin_password_confirm=password1&mail_driver=",
                dir.join("ainoto.db").display()
            );
            let app = if container {
                container_app(&dir)
            } else {
                app(&dir)
            };
            let (status, html) = call(app, "POST", "/setup", &body).await;
            assert_eq!(status, StatusCode::OK, "{html}");
            assert!(html.contains(expected), "{html}");
            assert_eq!(html.contains("ainoto serve"), !container);
            let env = std::fs::read_to_string(dir.join(".env")).unwrap();
            let host = if container { "0.0.0.0" } else { "127.0.0.1" };
            assert!(env.contains(&format!("APP_HOST={host}\n")), "{env}");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    /// Desk 사용자는 서버 용어를 모른다. 이 PC 에 맞는 값을 채우고 나머지는 묻지 않는다.
    #[tokio::test]
    async fn desktop_form_is_prefilled_for_this_pc() {
        let dir = temp_dir();
        let (_, html) = call(desktop_app(&dir), "GET", "/setup", "").await;
        assert!(html.contains(r#"name="base_url" value="http:&#x2f;&#x2f;127.0.0.1:4100""#));
        assert!(html.contains(r#"<option value="" selected>"#), "메일 없음");
        for text in ["수신 주소", "리버스 프록시", "실행 환경", "콘솔"] {
            assert!(!html.contains(text), "{text}");
        }
        let (_, html) = call(desktop_app(&dir), "POST", "/setup", "code=nope").await;
        assert!(html.contains("AINoto Desk 창에 표시된 코드"));

        let (_, html) = call(app(&dir), "GET", "/setup", "").await;
        assert!(html.contains(r#"name="base_url" value="""#));
        assert!(html.contains("리버스 프록시"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 화면에 없는 값은 요청이 다르게 보내도 고정한다.
    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn desktop_install_stays_on_this_pc() {
        let dir = temp_dir();
        let mut form: Form = [("app_host", "0.0.0.0"), ("trust_proxy", "1")]
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .into();
        fix_values(&desktop_app(&dir), &mut form);
        for (key, value) in [
            ("app_env", "desktop"),
            ("app_host", "127.0.0.1"),
            ("app_port", "4100"),
            ("trust_proxy", ""),
            ("db_path", "storage/ainoto.db"),
        ] {
            assert_eq!(form.get(key).map(String::as_str), Some(value), "{key}");
        }
        let done = page("done.html", context! { auto_start => true })
            .unwrap()
            .0;
        assert!(done.contains("자동으로 시작") && !done.contains("ainoto serve"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn env_file_is_never_overwritten() {
        let dir = temp_dir();
        let path = dir.join(".env");
        write_new(&path, "A=1\n").unwrap();
        assert!(write_new(&path, "A=2\n").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "A=1\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
