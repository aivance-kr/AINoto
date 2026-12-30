//! 설치 입력값 검증과 `.env` 내용 생성.

use argon2::password_hash::rand_core::{OsRng, RngCore};
use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
use std::collections::HashMap;

pub type Form = HashMap<String, String>;

/// 검증을 마친 설치 값
pub struct Setup {
    pub database_url: String,
    pub board_name: String,
    pub admin_email: String,
    pub admin_password: String,
    /// `.env` 에 쓸 항목(순서 유지)
    pub env: Vec<(&'static str, String)>,
}

/// 폼 값 검증. 실패하면 화면에 보여 줄 오류를 모두 모아 돌려준다.
pub fn parse(form: &Form, db_scheme: &str) -> Result<Setup, Vec<String>> {
    let mut errors = Vec::new();
    // 줄바꿈 같은 제어문자는 .env 에 다른 설정을 끼워 넣을 수 있어 거부한다
    if form.values().any(|v| v.chars().any(char::is_control)) {
        errors.push("입력값에 줄바꿈·제어문자를 쓸 수 없습니다".to_string());
    }
    let raw = |k: &str| form.get(k).map(String::as_str).unwrap_or("");
    let get = |k: &str| raw(k).trim();
    let mut need = |ok: bool, msg: &str| {
        if !ok {
            errors.push(msg.to_string());
        }
    };

    let app_name = get("app_name");
    need(
        (1..=60).contains(&app_name.chars().count()),
        "사이트명은 1~60자로 입력하세요",
    );
    let app_env = get("app_env");
    need(
        matches!(app_env, "production" | "desktop" | "development"),
        "실행 환경을 선택하세요",
    );
    let production = app_env == "production";
    let desktop = app_env == "desktop";
    let proxy = !get("trust_proxy").is_empty();

    let base_url = get("base_url").trim_end_matches('/');
    let (https, authority) = match base_url.split_once("://") {
        Some(("https", rest)) => (true, rest),
        Some(("http", rest)) => (false, rest),
        _ => (false, ""),
    };
    need(
        !authority.is_empty() && authority.chars().all(is_host_char),
        "서비스 주소는 http(s)://도메인[:포트] 형식으로 입력하세요(경로 없이)",
    );

    // 데스크톱은 인터넷 공개를 지원하지 않는다: 프록시 없는 HTTP 로만 쓴다(서버도 부팅 때 확인한다)
    need(
        !(desktop && https),
        "데스크톱 환경의 서비스 주소는 http:// 로 입력하세요",
    );
    need(
        !(desktop && proxy),
        "데스크톱 환경에서는 리버스 프록시를 쓸 수 없습니다",
    );

    let app_host = get("app_host");
    need(
        app_host.parse::<std::net::IpAddr>().is_ok(),
        "수신 주소는 IP 주소로 입력하세요",
    );
    let app_port = get("app_port");
    need(is_port(app_port), "수신 포트는 1~65535 입니다");

    let database_url = if db_scheme == "sqlite" {
        let db_path = get("db_path");
        // `?`·`#`·`%` 는 URL 에서 다른 뜻이라 경로로 받지 않는다
        need(
            !db_path.is_empty() && !db_path.ends_with('/') && !db_path.contains(['?', '#', '%']),
            "DB 파일 경로를 확인하세요(?, #, % 는 쓸 수 없습니다)",
        );
        format!("sqlite://{db_path}")
    } else {
        let db_host = get("db_host");
        need(
            !db_host.is_empty() && db_host.chars().all(is_host_char),
            "DB 호스트를 확인하세요",
        );
        let db_port = get("db_port");
        need(is_port(db_port), "DB 포트는 1~65535 입니다");
        let db_name = get("db_name");
        need(
            !db_name.is_empty()
                && db_name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-".contains(c)),
            "DB 이름은 영문·숫자·_- 만 쓸 수 있습니다",
        );
        let db_user = get("db_user");
        need(!db_user.is_empty(), "DB 사용자를 입력하세요");
        format!(
            "{db_scheme}://{}:{}@{db_host}:{db_port}/{db_name}",
            percent_encode(db_user),
            percent_encode(raw("db_password")),
        )
    };

    let board_name = get("board_name");
    need(
        (1..=80).contains(&board_name.chars().count()),
        "기본 게시판 이름은 1~80자로 입력하세요",
    );

    let admin_email = get("admin_email");
    let admin_password = raw("admin_password");
    // 이메일·비밀번호 오류를 한 번에 모두 보여 준다
    for result in [
        crate::admin_seeder::validate_email(admin_email),
        crate::admin_seeder::validate_password(admin_password),
    ] {
        if let Err(e) = result {
            need(false, &e);
        }
    }
    need(
        admin_password == raw("admin_password_confirm"),
        "운영자 비밀번호 확인이 일치하지 않습니다",
    );

    let mail_driver = get("mail_driver");
    let mut mail: Vec<(&'static str, String)> = Vec::new();
    match mail_driver {
        "" => need(!production, "운영 환경에서는 메일 설정이 필요합니다"),
        "brevo" => {
            need(
                !get("brevo_api_key").is_empty(),
                "Brevo API 키를 입력하세요",
            );
            need(!get("mail_from").is_empty(), "메일 발신 주소를 입력하세요");
            mail = vec![
                ("MAIL_DRIVER", "brevo".into()),
                ("BREVO_API_KEY", get("brevo_api_key").into()),
                ("MAIL_FROM", get("mail_from").into()),
            ];
        }
        "smtp" => {
            let port = get("smtp_port");
            let tls = get("smtp_tls");
            need(!get("smtp_host").is_empty(), "SMTP 호스트를 입력하세요");
            need(is_port(port), "SMTP 포트는 1~65535 입니다");
            need(
                matches!(tls, "starttls" | "tls" | "none"),
                "SMTP 암호화 방식을 선택하세요",
            );
            need(!get("mail_from").is_empty(), "메일 발신 주소를 입력하세요");
            mail = vec![
                ("MAIL_DRIVER", "smtp".into()),
                ("SMTP_HOST", get("smtp_host").into()),
                ("SMTP_PORT", port.into()),
                ("SMTP_USER", get("smtp_user").into()),
                ("SMTP_PASSWORD", raw("smtp_password").into()),
                ("SMTP_FROM", get("mail_from").into()),
                ("SMTP_TLS", tls.into()),
            ];
        }
        _ => need(false, "메일 발송 방식을 선택하세요"),
    }

    if !errors.is_empty() {
        return Err(errors);
    }

    let force_https = https && proxy;
    let mut env: Vec<(&'static str, String)> = vec![
        ("APP_ENV", app_env.into()),
        ("APP_NAME", app_name.into()),
        ("APP_HOST", app_host.into()),
        ("APP_PORT", app_port.into()),
        ("APP_BASE_URL", base_url.into()),
        ("DATABASE_URL", database_url.clone()),
        ("AUTO_MIGRATE", "true".into()),
        ("SESSION_SECURE", https.to_string()),
        ("TRUST_PROXY", proxy.to_string()),
        ("FORCE_HTTPS", force_https.to_string()),
    ];
    if force_https {
        env.push(("FORCE_HTTPS_HOSTS", strip_port(authority).into()));
    }
    env.extend([
        ("JWT_SECRET", BASE64.encode(random::<48>())),
        ("VIEW_HASH_SALT", BASE64.encode(random::<32>())),
        ("TOTP_ENCRYPTION_KEY", BASE64.encode(random::<32>())),
        ("MAX_BODY_MB", "20".into()),
    ]);
    env.extend(mail);

    Ok(Setup {
        database_url,
        board_name: board_name.into(),
        admin_email: admin_email.into(),
        admin_password: admin_password.into(),
        env,
    })
}

fn is_host_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || ".-:[]".contains(c)
}

fn is_port(value: &str) -> bool {
    value.parse::<u16>().is_ok_and(|p| p > 0)
}

fn strip_port(authority: &str) -> &str {
    match authority.rsplit_once(':') {
        Some((host, port)) if is_port(port) => host,
        _ => authority,
    }
}

/// URL 의 사용자·비밀번호에 들어가는 예약문자를 인코딩한다
fn percent_encode(value: &str) -> String {
    value
        .bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

pub fn random<const N: usize>() -> [u8; N] {
    let mut buf = [0u8; N];
    OsRng.fill_bytes(&mut buf);
    buf
}

/// `.env` 본문. 따옴표가 필요 없는 값은 그대로 쓴다(배포 스크립트가 sed 로 읽는다).
pub fn render_env(env: &[(&str, String)]) -> String {
    let mut out =
        String::from("# ainoto-install 이 생성했습니다. 값을 바꾸면 서버를 다시 시작하세요.\n");
    for (key, value) in env {
        let plain = value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:@%+=,-".contains(c));
        if plain {
            out.push_str(&format!("{key}={value}\n"));
        } else {
            let escaped = value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('$', "\\$");
            out.push_str(&format!("{key}=\"{escaped}\"\n"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> Form {
        [
            ("app_name", "우리 게시판"),
            ("app_env", "production"),
            ("base_url", "https://board.example.com/"),
            ("app_host", "127.0.0.1"),
            ("app_port", "13041"),
            ("trust_proxy", "1"),
            ("db_host", "127.0.0.1"),
            ("db_port", "3306"),
            ("db_name", "ainoto"),
            ("db_user", "noto"),
            ("db_password", "p@ss:w/rd #1"),
            ("board_name", "자유게시판"),
            ("admin_email", "admin@example.com"),
            ("admin_password", "password1"),
            ("admin_password_confirm", "password1"),
            ("mail_driver", "brevo"),
            ("brevo_api_key", "xkeysib-abc"),
            ("mail_from", "AINoto <no-reply@example.com>"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    fn get<'a>(s: &'a Setup, key: &str) -> Option<&'a str> {
        s.env
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.as_str())
    }

    fn errors(change: &[(&str, &str)]) -> Vec<String> {
        let mut f = form();
        for (k, v) in change {
            f.insert(k.to_string(), v.to_string());
        }
        parse(&f, "mysql").err().unwrap_or_default()
    }

    #[test]
    fn builds_production_env_behind_https_proxy() {
        let s = parse(&form(), "mysql").expect("valid");
        assert_eq!(
            s.database_url,
            "mysql://noto:p%40ss%3Aw%2Frd%20%231@127.0.0.1:3306/ainoto"
        );
        for (k, v) in [
            ("APP_ENV", "production"),
            ("APP_BASE_URL", "https://board.example.com"),
            ("APP_PORT", "13041"),
            ("AUTO_MIGRATE", "true"),
            ("SESSION_SECURE", "true"),
            ("TRUST_PROXY", "true"),
            ("FORCE_HTTPS", "true"),
            ("FORCE_HTTPS_HOSTS", "board.example.com"),
            ("MAIL_DRIVER", "brevo"),
        ] {
            assert_eq!(get(&s, k), Some(v), "{k}");
        }
        // 운영자 비밀번호는 .env 에 남기지 않는다
        assert!(!render_env(&s.env).contains("password1"));
    }

    #[test]
    fn sqlite_needs_only_a_file_path() {
        let mut f = form();
        f.retain(|k, _| !k.starts_with("db_"));
        f.insert("db_path".into(), "storage/ainoto.db".into());
        let s = parse(&f, "sqlite").expect("valid");
        assert_eq!(s.database_url, "sqlite://storage/ainoto.db");
        for bad in ["", "storage/", "a.db?mode=memory", "a#b.db", "a%20b.db"] {
            f.insert("db_path".into(), bad.into());
            assert!(parse(&f, "sqlite").is_err(), "{bad}");
        }
    }

    #[test]
    fn default_board_name_is_required_and_fits_the_column() {
        assert_eq!(parse(&form(), "mysql").unwrap().board_name, "자유게시판");
        assert!(errors(&[("board_name", &"가".repeat(80))]).is_empty());
        for bad in ["", "  ", &"가".repeat(81)] {
            assert_eq!(errors(&[("board_name", bad)]).len(), 1, "{bad}");
        }
    }

    #[test]
    fn generates_fresh_secrets_of_required_length() {
        let a = parse(&form(), "mysql").unwrap();
        let b = parse(&form(), "mysql").unwrap();
        for k in ["JWT_SECRET", "VIEW_HASH_SALT", "TOTP_ENCRYPTION_KEY"] {
            assert!(get(&a, k).unwrap().len() >= 32, "{k}");
            assert_ne!(get(&a, k), get(&b, k), "{k}");
        }
        let key = BASE64
            .decode(get(&a, "TOTP_ENCRYPTION_KEY").unwrap())
            .unwrap();
        assert_eq!(key.len(), 32);
    }

    #[test]
    fn plain_http_without_proxy_does_not_force_https() {
        let mut f = form();
        f.insert("base_url".into(), "http://10.0.0.5:3000".into());
        f.remove("trust_proxy");
        let s = parse(&f, "mysql").unwrap();
        assert_eq!(get(&s, "SESSION_SECURE"), Some("false"));
        assert_eq!(get(&s, "FORCE_HTTPS"), Some("false"));
        assert_eq!(get(&s, "FORCE_HTTPS_HOSTS"), None);
    }

    #[test]
    fn development_may_skip_mail_but_production_may_not() {
        assert!(errors(&[("mail_driver", "")])
            .iter()
            .any(|e| e.contains("메일")));
        assert!(errors(&[("mail_driver", ""), ("app_env", "development")]).is_empty());
    }

    #[test]
    fn desktop_skips_mail_and_is_fixed_to_plain_http() {
        let desktop = [
            ("app_env", "desktop"),
            ("base_url", "http://127.0.0.1:3000"),
            ("trust_proxy", ""),
            ("mail_driver", ""),
        ];
        let mut f = form();
        f.extend(desktop.map(|(k, v)| (k.to_string(), v.to_string())));
        let s = parse(&f, "mysql").expect("valid");
        for (k, v) in [
            ("APP_ENV", "desktop"),
            ("AUTO_MIGRATE", "true"),
            ("SESSION_SECURE", "false"),
            ("TRUST_PROXY", "false"),
            ("FORCE_HTTPS", "false"),
        ] {
            assert_eq!(get(&s, k), Some(v), "{k}");
        }
        assert_eq!(get(&s, "MAIL_DRIVER"), None);
        for change in [("base_url", "https://a.example.com"), ("trust_proxy", "1")] {
            let mut bad = desktop.to_vec();
            bad.push(change);
            assert_eq!(errors(&bad).len(), 1, "{change:?}");
        }
        // 메일을 고르면 운영과 같은 항목을 요구한다
        let mut mail = desktop.to_vec();
        mail.extend([("mail_driver", "brevo"), ("mail_from", "")]);
        assert_eq!(errors(&mail).len(), 1);
    }

    #[test]
    fn rejects_bad_input() {
        for change in [
            ("app_name", ""),
            ("app_name", "a\nJWT_SECRET=x"),
            ("app_env", "prod"),
            ("base_url", "board.example.com"),
            ("base_url", "https://board.example.com/sub"),
            ("app_port", "0"),
            ("app_host", "a b"),
            ("db_host", "db/evil"),
            ("db_name", "a?b"),
            ("db_user", ""),
            ("admin_email", "admin"),
            ("admin_password_confirm", "password2"),
            ("brevo_api_key", ""),
            ("mail_from", ""),
        ] {
            assert!(!errors(&[change]).is_empty(), "{change:?}");
        }
    }

    #[test]
    fn admin_errors_are_all_shown_without_env_names() {
        let errors = errors(&[
            ("admin_email", "admin"),
            ("admin_password", "short"),
            ("admin_password_confirm", "short"),
        ]);
        assert!(
            errors.iter().any(|e| e.contains("운영자 이메일")),
            "{errors:?}"
        );
        assert!(
            errors.iter().any(|e| e.contains("운영자 비밀번호")),
            "{errors:?}"
        );
        // 시더용 환경변수 이름은 웹 화면에 내보내지 않는다
        assert!(
            !errors.iter().any(|e| e.contains("ADMIN_SEED")),
            "{errors:?}"
        );
    }

    #[test]
    fn env_values_survive_dotenv_parsing() {
        let tricky = vec![
            ("A", "우리 게시판".to_string()),
            ("B", r#"a "b" $HOME \n #c 'd'"#.to_string()),
            ("C", "13041".to_string()),
            ("D", String::new()),
        ];
        let text = render_env(&tricky);
        let parsed: Vec<(String, String)> = dotenvy::from_read_iter(text.as_bytes())
            .collect::<Result<_, _>>()
            .expect("parse");
        for ((k, v), (pk, pv)) in tricky.iter().zip(&parsed) {
            assert_eq!((*k, v), (pk.as_str(), pv));
        }
        assert_eq!(parsed.len(), tricky.len());
        // 배포 스크립트가 sed 로 읽는 값은 따옴표가 없어야 한다
        assert!(text.contains("\nC=13041\n"));
    }
}
