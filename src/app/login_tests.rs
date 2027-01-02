//! 로그인/로그아웃·AuthFilter HTTP 통합 테스트 (이슈 #71). DB 필요: schema_tests.rs 와 같은 환경변수.
//! `aileno::testing` 은 프레임워크 crate 의 `cfg(test)` 전용이라 쓸 수 없어, 최소 클라이언트를 여기에 둔다.

use crate::app::filters::auth_filter::AuthFilter;
use crate::app::schema_tests::{with_schema, MIGRATOR};
use crate::app::services::{auth::percent_encode, email_verification as ev};
use crate::framework::db::DbPool;
use crate::framework::dialect::utc_ago;
use crate::framework::{
    config::AppConfig,
    core::{App, AppResult, Ctx},
};
use axum::{
    body::{to_bytes, Body},
    extract::ConnectInfo,
    http::{header, Method, Request, StatusCode},
    Router,
};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use tower::ServiceExt;

async fn protected(ctx: Ctx) -> AppResult {
    ctx.redirect("/")
}

pub(super) struct Res {
    pub(super) status: StatusCode,
    location: Option<String>,
    pub(super) body: String,
    pub(super) content_disposition: Option<String>,
    pub(super) x_robots: Option<String>,
    pub(super) content_type: Option<String>,
    pub(super) cache_control: Option<String>,
    pub(super) referrer_policy: Option<String>,
    pub(super) csp: Option<String>,
    pub(super) retry_after: Option<String>,
}

impl Res {
    pub(super) fn location(&self) -> Option<&str> {
        self.location.as_deref()
    }
}

pub(super) struct Client {
    router: Router,
    cookies: BTreeMap<String, String>,
    /// 소켓 주소(`ConnectInfo`). 없으면 앱이 IP 를 "unknown" 으로 본다.
    peer: Option<SocketAddr>,
}

impl Client {
    /// 지금 브라우저가 들고 있는 쿠키 값
    pub(super) fn cookie(&self, name: &str) -> Option<&str> {
        self.cookies.get(name).map(String::as_str)
    }

    /// 같은 앱·DB 에 쿠키가 비어 있는 새 클라이언트(다른 사용자 시뮬레이션용).
    pub(super) fn fresh(&self) -> Client {
        Client {
            router: self.router.clone(),
            cookies: BTreeMap::new(),
            peer: self.peer,
        }
    }

    /// 이후 요청의 클라이언트 IP 를 바꾼다(IP 차단 테스트용).
    pub(super) fn with_ip(mut self, ip: &str) -> Client {
        self.peer = Some(SocketAddr::new(ip.parse().unwrap(), 40000));
        self
    }

    async fn send(
        &mut self,
        method: Method,
        path: &str,
        form: Option<String>,
        referer: Option<&str>,
    ) -> Res {
        let (ct, body) = match form {
            Some(f) => (
                Some("application/x-www-form-urlencoded".to_string()),
                f.into_bytes(),
            ),
            None => (None, Vec::new()),
        };
        self.send_raw(method, path, ct, body, referer, &[]).await
    }

    async fn send_raw(
        &mut self,
        method: Method,
        path: &str,
        content_type: Option<String>,
        raw: Vec<u8>,
        referer: Option<&str>,
        extra: &[(&str, String)],
    ) -> Res {
        let mut b = Request::builder()
            .method(method)
            .uri(path)
            .header(header::HOST, "localhost");
        if !self.cookies.is_empty() {
            let c: Vec<String> = self
                .cookies
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect();
            b = b.header(header::COOKIE, c.join("; "));
        }
        if let Some(r) = referer {
            b = b.header(header::REFERER, r);
        }
        for (k, v) in extra {
            b = b.header(*k, v);
        }
        if let Some(ct) = content_type {
            b = b.header(header::CONTENT_TYPE, ct);
        }
        let body = Body::from(raw);
        let mut req = b.body(body).unwrap();
        if let Some(peer) = self.peer {
            req.extensions_mut().insert(ConnectInfo(peer));
        }
        let res = self.router.clone().oneshot(req).await.unwrap();
        let (parts, body) = res.into_parts();
        for v in parts.headers.get_all(header::SET_COOKIE) {
            let raw = v.to_str().unwrap();
            let mut it = raw.split(';');
            if let Some((n, val)) = it.next().and_then(|nv| nv.split_once('=')) {
                let gone = val.is_empty() || it.any(|a| a.trim().eq_ignore_ascii_case("max-age=0"));
                if gone {
                    self.cookies.remove(n.trim());
                } else {
                    self.cookies.insert(n.trim().into(), val.into());
                }
            }
        }
        Res {
            status: parts.status,
            location: parts
                .headers
                .get(header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(String::from),
            x_robots: parts
                .headers
                .get("x-robots-tag")
                .and_then(|v| v.to_str().ok())
                .map(String::from),
            content_disposition: parts
                .headers
                .get(header::CONTENT_DISPOSITION)
                .and_then(|v| v.to_str().ok())
                .map(String::from),
            content_type: parts
                .headers
                .get(header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .map(String::from),
            cache_control: parts
                .headers
                .get(header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok())
                .map(String::from),
            referrer_policy: parts
                .headers
                .get(header::REFERRER_POLICY)
                .and_then(|v| v.to_str().ok())
                .map(String::from),
            csp: parts
                .headers
                .get(header::CONTENT_SECURITY_POLICY)
                .and_then(|v| v.to_str().ok())
                .map(String::from),
            retry_after: parts
                .headers
                .get(header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .map(String::from),
            // minijinja 는 `/` 를 `&#x2f;` 로 이스케이프한다(브라우저는 원래 값으로 해석). 단언을 쉽게 하려고 되돌린다
            body: String::from_utf8_lossy(&to_bytes(body, usize::MAX).await.unwrap())
                .replace("&#x2f;", "/"),
        }
    }

    pub(super) async fn get(&mut self, path: &str) -> Res {
        self.send(Method::GET, path, None, None).await
    }

    /// `Referer` 헤더를 붙인 GET (방문 통계 유입 테스트용)
    pub(super) async fn get_with_referer(&mut self, path: &str, referer: &str) -> Res {
        self.send(Method::GET, path, None, Some(referer)).await
    }

    pub(super) async fn csrf(&mut self) -> String {
        // `/register` 는 캡차 정답을 새로 써서 쓰지 않는다
        let marker = "name=\"_csrf_token\" value=\"";
        let mut html = self.get("/password/forgot").await.body;
        // 메일 없는 설치는 이 화면에 폼이 없다(로그인했다면 상단 로그아웃 폼에 토큰이 있다)
        if !html.contains(marker) {
            html = self.get("/login").await.body;
        }
        let s = html.find(marker).expect("CSRF 토큰 없음") + marker.len();
        html[s..s + html[s..].find('"').unwrap()].to_string()
    }

    fn encode(fields: &[(&str, &str)]) -> String {
        fields
            .iter()
            .map(|(k, v)| format!("{}={}", percent_encode(k), percent_encode(v)))
            .collect::<Vec<_>>()
            .join("&")
    }

    pub(super) async fn post(&mut self, path: &str, fields: &[(&str, &str)]) -> Res {
        let token = self.csrf().await;
        let mut all = fields.to_vec();
        all.push(("_csrf_token", &token));
        self.send(Method::POST, path, Some(Self::encode(&all)), None)
            .await
    }

    /// multipart POST. `token` 이 Some 이면 `X-CSRF-TOKEN` 헤더로, None 이면 `_csrf_token` 필드로 보낸다.
    /// `files` 는 (필드명, 파일명, content-type, 바이트).
    pub(super) async fn post_multipart(
        &mut self,
        path: &str,
        fields: &[(&str, &str)],
        files: &[(&str, &str, &str, &[u8])],
        header_token: bool,
    ) -> Res {
        let token = self.csrf().await;
        let boundary = "----ainotoTestBoundary";
        let mut body: Vec<u8> = Vec::new();
        let mut texts: Vec<(&str, &str)> = fields.to_vec();
        if !header_token {
            texts.push(("_csrf_token", &token));
        }
        for (k, v) in texts {
            body.extend_from_slice(
                format!(
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n"
                )
                .as_bytes(),
            );
        }
        for (field, name, mime, bytes) in files {
            body.extend_from_slice(
                format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\nContent-Type: {mime}\r\n\r\n")
                    .as_bytes(),
            );
            body.extend_from_slice(bytes);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        let extra: Vec<(&str, String)> = if header_token {
            vec![("x-csrf-token", token)]
        } else {
            vec![]
        };
        self.send_raw(
            Method::POST,
            path,
            Some(format!("multipart/form-data; boundary={boundary}")),
            body,
            None,
            &extra,
        )
        .await
    }

    /// CSRF 없이 multipart POST (거부 확인용)
    pub(super) async fn post_multipart_no_csrf(&mut self, path: &str) -> Res {
        let boundary = "----ainotoTestBoundary";
        let body = format!("--{boundary}--\r\n").into_bytes();
        self.send_raw(
            Method::POST,
            path,
            Some(format!("multipart/form-data; boundary={boundary}")),
            body,
            None,
            &[],
        )
        .await
    }

    pub(super) async fn post_no_csrf(&mut self, path: &str) -> Res {
        self.send(Method::POST, path, Some(String::new()), None)
            .await
    }

    /// 지정한 토큰으로 POST (다른 세션 토큰 재사용 공격 시뮬레이션용)
    pub(super) async fn post_with_token(
        &mut self,
        path: &str,
        fields: &[(&str, &str)],
        token: &str,
    ) -> Res {
        let mut all = fields.to_vec();
        all.push(("_csrf_token", token));
        self.send(Method::POST, path, Some(Self::encode(&all)), None)
            .await
    }

    pub(super) fn sid(&self) -> Option<String> {
        self.cookies.get("id").cloned()
    }

    /// 세션 쿠키를 지정한 값으로 덮어쓴다(유출된 이전 세션 ID 재사용 시뮬레이션용).
    pub(super) fn set_sid(&mut self, sid: &str) {
        self.cookies.insert("id".into(), sid.into());
    }
}

/// 앱 테스트 공용 락. 일반 테스트는 읽기(병렬), 프로세스 전역 상태(테마 오버레이)를 바꾸는 테스트는 쓰기(단독).
static APP_LOCK: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

/// 임시 스키마 + 앱 라우터를 만들어 `body` 를 실행한다. 읽기 락을 잡아 테마 테스트(쓰기 락)와 겹치지 않는다.
pub(super) async fn with_app<F, Fut>(body: F)
where
    F: FnOnce(Client, DbPool) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let _lock = APP_LOCK.read().await;
    run_app(body).await;
}

/// `with_app` 과 같지만 쓰기 락으로 다른 모든 앱 테스트와 겹치지 않게 단독 실행한다(전역 오버레이를 바꾸는 테스트용).
pub(super) async fn with_app_exclusive<F, Fut>(body: F)
where
    F: FnOnce(Client, DbPool) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let _lock = APP_LOCK.write().await;
    run_app_with(|app| app, body).await;
}

/// `with_app_exclusive` 와 같지만 테스트 전용 라우트를 `extra` 로 덧붙인다(세션 값을 직접 조작하는 테스트용).
pub(super) async fn with_app_exclusive_extra<F, Fut>(extra: fn(App) -> App, body: F)
where
    F: FnOnce(Client, DbPool) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    let _lock = APP_LOCK.write().await;
    run_app_with(extra, body).await;
}

async fn run_app<F, Fut>(body: F)
where
    F: FnOnce(Client, DbPool) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    run_app_with(|app| app, body).await;
}

async fn run_app_with<F, Fut>(extra: fn(App) -> App, body: F)
where
    F: FnOnce(Client, DbPool) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()> + Send + 'static,
{
    with_schema(|pool| async move {
        MIGRATOR.run(&pool).await.unwrap();
        // 부팅(main) 때와 같이 뷰 번역 함수를 등록한다
        crate::app::services::i18n::register();
        crate::app::services::mailer::register_view();
        let config = AppConfig::get();
        let app = App::with_pool(config, pool.clone()).view_dir("views");
        let guard = AuthFilter::with_db(app.db_handle());
        let app =
            extra(crate::routes(app, config)).group("/my", &[guard], |g| g.get("/page", protected));
        let client = Client {
            router: app.into_router(),
            cookies: BTreeMap::new(),
            peer: None,
        };
        body(client, pool).await;
    })
    .await;
}

/// 화면의 "a + b = ?" 를 풀어 답을 돌려준다.
pub(super) fn solve_captcha(html: &str) -> String {
    let question = html
        .split("자동가입 방지: ")
        .nth(1)
        .and_then(|s| s.split(" = ?").next())
        .expect("캡차 없음");
    question
        .split(" + ")
        .map(|n| n.trim().parse::<u32>().unwrap())
        .sum::<u32>()
        .to_string()
}

pub(super) async fn add_user(pool: &DbPool, email: &str, status: &str) -> i64 {
    let h = ev::hash_password("password123").unwrap();
    let id = ev::register_user(pool, email, &h, "tester").await.unwrap();
    // 신규회원 캡차 대상이 아니게 가입일을 앞당긴다
    crate::framework::dialect::query(sqlx::AssertSqlSafe(format!(
        "UPDATE users SET created_at = {iv0} WHERE id = ?",
        iv0 = utc_ago("8", "DAY")
    )))
    .bind(id)
    .execute(pool)
    .await
    .unwrap();
    if status != "pending" {
        // 실제로 활성이 되는 경로(인증 메일)와 같게 이메일 인증 시각도 채운다
        crate::framework::dialect::query(
            "UPDATE users SET status = ?, email_verified_at = created_at WHERE id = ?",
        )
        .bind(status)
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
    }
    id
}

const FAIL: &str = "이메일 또는 비밀번호가 일치하지 않습니다.";

#[tokio::test]
async fn login_page_links_to_password_reset() {
    with_app(|mut c, _pool| async move {
        let page = c.get("/login").await;
        assert!(page.body.contains(r#"href="/password/forgot""#));
    })
    .await;
}

#[tokio::test]
async fn returns_to_original_page_with_query() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        let r = c.get("/my/page?x=1&y=2").await;
        assert_eq!(
            r.location(),
            Some("/login?next=%2Fmy%2Fpage%3Fx%3D1%26y%3D2")
        );
        let page = c.get(r.location().unwrap()).await;
        assert!(page
            .body
            .contains(r#"name="next" value="/my/page?x=1&amp;y=2""#));
        let r = c
            .post(
                "/login",
                &[
                    ("email", "A@test.dev"),
                    ("password", "password123"),
                    ("next", "/my/page?x=1&y=2"),
                ],
            )
            .await;
        assert_eq!(r.location(), Some("/my/page?x=1&y=2"));
        assert_eq!(c.get("/my/page").await.location(), Some("/"));
    })
    .await;
}

#[tokio::test]
async fn external_next_is_rejected() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        for bad in [
            "https://evil.test/",
            "//evil.test",
            "/\\evil.test",
            "javascript:alert(1)",
        ] {
            let r = c
                .post(
                    "/login",
                    &[
                        ("email", "a@test.dev"),
                        ("password", "password123"),
                        ("next", bad),
                    ],
                )
                .await;
            assert_eq!(r.location(), Some("/"), "{bad}");
            c.post("/logout", &[]).await;
        }
    })
    .await;
}

#[tokio::test]
async fn login_form_falls_back_to_same_host_referer() {
    with_app(|mut c, _pool| async move {
        let r = c
            .send(
                Method::GET,
                "/login",
                None,
                Some("http://localhost/boards/1?p=2"),
            )
            .await;
        assert!(r.body.contains(r#"name="next" value="/boards/1?p=2""#));
        let r = c
            .send(Method::GET, "/login", None, Some("http://evil.test/boards"))
            .await;
        assert!(r.body.contains(r#"name="next" value="/""#));
    })
    .await;
}

/// 가입 직후 `/login` 으로 넘어오면 Referer 가 가입 화면이다. 로그인 뒤 그 화면으로 돌아가면 안 된다(이슈 #121)
#[tokio::test]
async fn login_after_register_goes_home_not_back_to_register() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        for from in ["/register", "/verify-email/resend", "/password/forgot"] {
            let referer = format!("http://localhost{from}");
            let page = c.get_with_referer("/login", &referer).await;
            assert!(
                page.body.contains(r#"name="next" value="/""#),
                "{from}: 로그인 폼의 next"
            );
        }
        // 이미 열려 있던 폼이 보낸 next 도 홈으로 바꾼다
        let r = c
            .post(
                "/login",
                &[
                    ("email", "a@test.dev"),
                    ("password", "password123"),
                    ("next", "/register"),
                ],
            )
            .await;
        assert_eq!(r.location(), Some("/"));
        // 로그인한 상태로 가입 화면에서 「로그인」을 눌러도 홈으로 간다
        let r = c
            .get_with_referer("/login", "http://localhost/register")
            .await;
        assert_eq!(r.location(), Some("/"));
    })
    .await;
}

#[tokio::test]
async fn wrong_password_and_unknown_account_get_same_message() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        let a = c
            .post(
                "/login",
                &[("email", "a@test.dev"), ("password", "nope-nope-1")],
            )
            .await;
        let b = c
            .post(
                "/login",
                &[("email", "ghost@test.dev"), ("password", "nope-nope-1")],
            )
            .await;
        assert!(a.body.contains(FAIL) && b.body.contains(FAIL));
        assert!(!a
            .body
            .contains("verify-email/resend\">인증 메일 다시 받기</a></div>"));
        assert_eq!(c.get("/my/page").await.status, StatusCode::SEE_OTHER);
    })
    .await;
}

#[tokio::test]
async fn pending_with_correct_password_shows_resend_hint_and_no_session() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "p@test.dev", "pending").await;
        let r = c
            .post(
                "/login",
                &[("email", "p@test.dev"), ("password", "password123")],
            )
            .await;
        assert!(r.body.contains("이메일 인증이 완료되지 않았습니다."));
        assert!(r
            .body
            .contains("/verify-email/resend\">인증 메일 다시 받기</a></div>"));
        assert!(c
            .get("/my/page")
            .await
            .location()
            .unwrap()
            .starts_with("/login?next="));
    })
    .await;
}

#[tokio::test]
async fn withdrawn_account_cannot_login() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "w@test.dev", "withdrawn").await;
        let r = c
            .post(
                "/login",
                &[("email", "w@test.dev"), ("password", "password123")],
            )
            .await;
        assert!(r.body.contains(FAIL));
    })
    .await;
}

#[tokio::test]
async fn lockout_after_max_attempts() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        for _ in 0..AppConfig::get().login_max_attempts {
            let r = c
                .post(
                    "/login",
                    &[("email", "a@test.dev"), ("password", "wrong-pass-1")],
                )
                .await;
            assert!(r.body.contains(FAIL));
        }
        let r = c
            .post(
                "/login",
                &[("email", "a@test.dev"), ("password", "password123")],
            )
            .await;
        assert!(r.body.contains("로그인 시도가 너무 많습니다"));
        assert!(r.location().is_none());
    })
    .await;
}

#[tokio::test]
async fn session_id_changes_on_login_and_logout_destroys_session() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        c.get("/login").await;
        let before = c.sid();
        assert!(before.is_some());
        c.post(
            "/login",
            &[("email", "a@test.dev"), ("password", "password123")],
        )
        .await;
        assert_ne!(before, c.sid(), "로그인 후 세션 ID 가 바뀌어야 한다");
        assert_eq!(c.get("/my/page").await.location(), Some("/"));
        assert_eq!(c.cookie("ainoto_draft_done"), None);
        c.post("/logout", &[]).await;
        // 브라우저의 글쓰기 저장본을 모두 지우라는 신호(이슈 #138)
        assert_eq!(c.cookie("ainoto_draft_done"), Some("all"));
        assert!(c
            .get("/my/page")
            .await
            .location()
            .unwrap()
            .starts_with("/login?next="));
    })
    .await;
}

#[tokio::test]
async fn logout_requires_csrf_and_post() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        c.post(
            "/login",
            &[("email", "a@test.dev"), ("password", "password123")],
        )
        .await;
        let r = c.post_no_csrf("/logout").await;
        assert!(
            r.status.is_client_error(),
            "CSRF 없는 로그아웃은 거부: {}",
            r.status
        );
        assert_eq!(c.get("/my/page").await.location(), Some("/"));
        assert_eq!(
            c.get("/logout").await.status,
            StatusCode::METHOD_NOT_ALLOWED
        );
    })
    .await;
}

#[tokio::test]
async fn per_ip_limit_blocks_account_spraying() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        // 계정을 계속 바꿔도(계정+IP 제한에 안 걸림) IP 단위 상한에서 막힌다
        for i in 0..30 {
            let email = format!("ghost{i}@test.dev");
            let r = c
                .post("/login", &[("email", &email), ("password", "nope-nope-1")])
                .await;
            assert!(r.body.contains(FAIL), "{i}");
        }
        let r = c
            .post(
                "/login",
                &[("email", "a@test.dev"), ("password", "password123")],
            )
            .await;
        assert!(r.body.contains("로그인 시도가 너무 많습니다"));
        assert!(r.location().is_none());
    })
    .await;
}

#[tokio::test]
async fn auth_filter_rejects_session_of_withdrawn_account() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "a@test.dev", "active").await;
        c.post(
            "/login",
            &[("email", "a@test.dev"), ("password", "password123")],
        )
        .await;
        assert_eq!(c.get("/my/page").await.location(), Some("/"));
        // 로그인 후 탈퇴 처리되면 기존 세션은 더 이상 통과하지 못한다
        crate::framework::dialect::query("UPDATE users SET status = 'withdrawn'")
            .execute(&pool)
            .await
            .unwrap();
        let r = c.get("/my/page").await;
        assert!(r.location().unwrap().starts_with("/login?next="));
        // 세션이 파기되어 계정을 되살려도 다시 로그인해야 한다
        crate::framework::dialect::query("UPDATE users SET status = 'active'")
            .execute(&pool)
            .await
            .unwrap();
        assert!(c
            .get("/my/page")
            .await
            .location()
            .unwrap()
            .starts_with("/login?next="));
    })
    .await;
}

#[tokio::test]
async fn password_change_logs_out_other_sessions_only() {
    with_app(|mut c, pool| async move {
        add_user(&pool, "multi@test.dev", "active").await;
        let login = [("email", "multi@test.dev"), ("password", "password123")];
        let mut other = c.fresh();
        c.post("/login", &login).await;
        other.post("/login", &login).await;
        assert_eq!(other.get("/me").await.status, 200);

        let r = c
            .post(
                "/me/password",
                &[
                    ("current_password", "password123"),
                    ("password", "new-password-1"),
                    ("password_confirm", "new-password-1"),
                ],
            )
            .await;
        assert_eq!(r.location(), Some("/me"));
        // 바꾼 세션은 유지, 다른 기기는 로그아웃
        assert_eq!(c.get("/me").await.status, 200);
        assert_eq!(other.get("/me").await.location(), Some("/login?next=%2Fme"));
    })
    .await;
}

#[tokio::test]
async fn password_reset_logs_out_existing_sessions() {
    with_app(|mut c, pool| async move {
        let id = add_user(&pool, "reset-s@test.dev", "active").await;
        c.post(
            "/login",
            &[("email", "reset-s@test.dev"), ("password", "password123")],
        )
        .await;
        assert_eq!(c.get("/me").await.status, 200);
        crate::app::services::account::set_password_hash(
            &pool,
            id,
            &ev::hash_password("new-password-1").unwrap(),
        )
        .await
        .unwrap();
        // AuthFilter 가 없는 공개 화면에서도 비회원으로 본다
        assert_eq!(c.get("/login").await.status, 200);
        assert_eq!(c.get("/me").await.location(), Some("/login?next=%2Fme"));
    })
    .await;
}

const ME_LINK: &str = r#"<a href="/me">내 정보</a>"#;

#[tokio::test]
async fn header_shows_account_link_only_when_logged_in() {
    with_app(|mut c, pool| async move {
        let pages = ["/", "/newsletter", "/newsletter/confirm?token=x"];
        for path in pages {
            let r = c.get(path).await;
            assert_eq!(r.status, 200, "{path}");
            assert!(!r.body.contains(ME_LINK), "비로그인 {path}");
        }
        add_user(&pool, "menu@test.dev", "active").await;
        let login = [("email", "menu@test.dev"), ("password", "password123")];
        c.post("/login", &login).await;
        for path in pages {
            assert!(c.get(path).await.body.contains(ME_LINK), "로그인 {path}");
        }
    })
    .await;
}

/// 테마마다 레이아웃을 통째로 복제하므로 한 곳이라도 메뉴가 빠지면 잡는다.
#[test]
fn every_theme_layout_has_account_link() {
    let mut layouts = vec![std::path::PathBuf::from("views/layouts/base.html")];
    for dir in std::fs::read_dir("views/themes").unwrap() {
        let path = dir.unwrap().path().join("layouts/base.html");
        if path.exists() {
            layouts.push(path);
        }
    }
    assert!(layouts.len() > 1);
    for path in layouts {
        let html = std::fs::read_to_string(&path).unwrap();
        assert!(html.contains(ME_LINK), "{}", path.display());
    }
}
