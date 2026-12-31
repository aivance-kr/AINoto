//! 데이터 위치와 포트. Desk 설정은 `desk.json`, 게시판 설정은 데이터 디렉터리의 `.env` 가 맡는다.

use crate::{env_file, net::Address};
use std::io::ErrorKind;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};

pub const DEFAULT_PORT: u16 = 3000;
const LOOPBACK: &str = "127.0.0.1";

/// 브라우저가 열지 않는 포트(1024 이상만)
const BLOCKED: &[u16] = &[
    1719, 1720, 1723, 2049, 3659, 4045, 4190, 5060, 5061, 6000, 6566, 6665, 6666, 6667, 6668, 6669,
    6679, 6697, 10080,
];

/// 읽지 못하는 항목은 `other` 에 두었다가 그대로 다시 쓴다.
#[derive(Clone, Debug, Default, serde::Deserialize, serde::Serialize)]
#[serde(default)]
pub struct DeskJson {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// 같은 와이파이에서 접속 허용
    pub lan: bool,
    /// Desk 가 켜질 때 게시판도 켠다
    pub auto_serve: bool,
    /// 게시판이 켜진 동안 절전 방지
    pub keep_awake: bool,
    /// 주소가 여럿일 때 고른 것
    #[serde(skip_serializing_if = "Option::is_none")]
    pub address: Option<Ipv4Addr>,
    /// Desk 가 마지막으로 쓴 `APP_BASE_URL`. `.env` 와 다르면 운영자가 바꾼 것이다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// 바꾸지 않겠다고 답한 `APP_BASE_URL`. 같은 주소로는 다시 묻지 않는다
    #[serde(skip_serializing_if = "Option::is_none")]
    pub declined_base_url: Option<String>,
    #[serde(flatten)]
    other: serde_json::Map<String, serde_json::Value>,
}

/// 화면에서 바꿀 수 있는 것
#[derive(Clone, Debug, PartialEq, Eq, serde::Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub enum Change {
    Port(u16),
    Lan(bool),
    Address(Ipv4Addr),
    AutoServe(bool),
    KeepAwake(bool),
    /// 물어본 주소로 `APP_BASE_URL` 을 바꾼다
    BaseUrl(String),
    /// 물어본 주소로 바꾸지 않는다
    KeepBaseUrl(String),
}

/// 설정 화면에 보일 값
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct View {
    pub port: u16,
    pub lan: bool,
    pub auto_serve: bool,
    pub keep_awake: bool,
    pub addresses: Vec<Address>,
    /// 다른 기기에 알려 줄 주소. 허용하지 않았거나 네트워크가 없으면 없다
    pub address: Option<Ipv4Addr>,
    pub url: Option<String>,
    pub base_url: Option<String>,
    /// 운영자가 직접 정한 서비스 주소라 Desk 가 바꾸지 않는다
    pub base_url_is_custom: bool,
    /// 바꿀지 물어볼 서비스 주소
    pub new_base_url: Option<String>,
}

/// `home` 은 `%LOCALAPPDATA%\AINoto`.
#[derive(Clone)]
pub struct Paths {
    pub data_dir: PathBuf,
    pub desk_json: PathBuf,
}

impl Paths {
    pub fn new(home: &Path, data_override: Option<PathBuf>) -> Self {
        Self {
            data_dir: data_override.unwrap_or_else(|| home.join("data")),
            desk_json: home.join("desk.json"),
        }
    }
}

/// 설치가 끝났는지는 `.env` 로 본다(Docker 진입점과 같은 기준).
pub fn is_installed(data_dir: &Path) -> bool {
    data_dir.join(".env").is_file()
}

/// 파일이 깨졌으면 오류를 알려 엉뚱한 설정으로 켜지 않는다.
pub fn load(paths: &Paths) -> Result<DeskJson, String> {
    match std::fs::read_to_string(&paths.desk_json) {
        Ok(text) => serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("desk.json 을 읽을 수 없습니다: {e}")),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(DeskJson::default()),
        Err(e) => Err(format!("desk.json 을 읽을 수 없습니다: {e}")),
    }
}

/// `desk.json` → `.env` 의 `APP_PORT` → 3000.
pub fn port(paths: &Paths) -> Result<u16, String> {
    let env = std::fs::read_to_string(paths.data_dir.join(".env")).unwrap_or_default();
    Ok(effective_port(&load(paths)?, &env))
}

fn effective_port(desk: &DeskJson, env: &str) -> u16 {
    desk.port
        .filter(|p| *p != 0)
        .or_else(|| env_port(env))
        .unwrap_or(DEFAULT_PORT)
}

fn env_port(env: &str) -> Option<u16> {
    env_file::get(env, "APP_PORT")?
        .parse()
        .ok()
        .filter(|p| *p != 0)
}

pub fn check_port(port: u16) -> Result<(), String> {
    if port < 1024 {
        Err("포트는 1024~65535 에서 고르세요.".into())
    } else if BLOCKED.contains(&port) {
        Err(format!(
            "{port} 포트는 브라우저가 막습니다. 다른 포트를 고르세요."
        ))
    } else {
        Ok(())
    }
}

pub fn view(paths: &Paths, addresses: Vec<Address>) -> Result<View, String> {
    let desk = load(paths)?;
    let env = read_env(paths)?.unwrap_or_default();
    let port = effective_port(&desk, &env);
    let address = lan_address(&desk, &addresses);
    let base_url = env_file::get(&env, "APP_BASE_URL").filter(|url| !url.is_empty());
    Ok(View {
        port,
        lan: desk.lan,
        auto_serve: desk.auto_serve,
        keep_awake: desk.keep_awake,
        address,
        url: address.map(|ip| http_url(&ip.to_string(), port)),
        base_url: base_url.map(String::from),
        base_url_is_custom: !is_ours(&desk, &env),
        new_base_url: new_base_url(&desk, &env, &addresses),
        addresses,
    })
}

/// 바꾼 값을 `desk.json` 과 `.env` 에 쓴다. 켜져 있는 서버를 다시 시작해야 하면 `true` 다.
pub fn apply(paths: &Paths, change: Change, addresses: &[Address]) -> Result<bool, String> {
    let mut desk = load(paths)?;
    let old_env = read_env(paths)?;
    let mut env = old_env.clone();
    let mut restart = false;
    match change {
        Change::Port(port) => {
            check_port(port)?;
            restart = effective_port(&desk, env.as_deref().unwrap_or_default()) != port;
            if let Some(env) = &mut env {
                if is_ours(&desk, env) {
                    let host = env_file::get(env, "APP_BASE_URL").and_then(split_url);
                    let url = http_url(host.map_or(LOOPBACK, |(host, _)| host), port);
                    *env = env_file::set(env, "APP_BASE_URL", &url);
                    desk.base_url = Some(url);
                }
                *env = env_file::set(env, "APP_PORT", &port.to_string());
            }
            desk.port = Some(port);
            desk.declined_base_url = None;
        }
        Change::Lan(on) => {
            restart = desk.lan != on;
            desk.lan = on;
            desk.declined_base_url = None;
        }
        Change::Address(ip) => desk.address = Some(ip),
        Change::AutoServe(on) => desk.auto_serve = on,
        Change::KeepAwake(on) => desk.keep_awake = on,
        Change::BaseUrl(url) => {
            let text = env.as_deref().unwrap_or_default();
            // 물어본 뒤에 주소나 `.env` 가 바뀌었으면 덮지 않는다
            if new_base_url(&desk, text, addresses).as_ref() != Some(&url) {
                return Err("그사이 주소가 바뀌었습니다. 다시 확인해 주세요.".into());
            }
            env = Some(env_file::set(text, "APP_BASE_URL", &url));
            desk.base_url = Some(url);
            desk.declined_base_url = None;
            restart = true;
        }
        Change::KeepBaseUrl(url) => desk.declined_base_url = Some(url),
    }

    let env_path = paths.data_dir.join(".env");
    let env_changed = env != old_env;
    if let Some(env) = env.filter(|_| env_changed) {
        env_file::write_atomic(&env_path, &env)
            .map_err(|e| format!(".env 를 저장하지 못했습니다: {e}"))?;
    }
    let json = serde_json::to_string_pretty(&desk).map_err(|e| e.to_string())?;
    env_file::write_atomic(&paths.desk_json, &json).map_err(|e| {
        // 둘 중 하나만 바뀐 채로 두지 않는다
        if let Some(old) = old_env.filter(|_| env_changed) {
            let _ = env_file::write_atomic(&env_path, &old);
        }
        format!("desk.json 을 저장하지 못했습니다: {e}")
    })?;
    Ok(restart)
}

/// 설치 전이면 `None`. 읽지 못하면 고칠 수도 없으므로 오류로 알린다.
fn read_env(paths: &Paths) -> Result<Option<String>, String> {
    match std::fs::read_to_string(paths.data_dir.join(".env")) {
        Ok(text) => Ok(Some(text)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!(".env 를 읽을 수 없습니다: {e}")),
    }
}

/// 고른 주소가 지금 없으면 가장 그럴듯한 주소를 쓴다.
fn lan_address(desk: &DeskJson, addresses: &[Address]) -> Option<Ipv4Addr> {
    let chosen = |a: &&Address| Some(a.ip) == desk.address;
    let address = addresses.iter().find(chosen).or(addresses.first())?;
    desk.lan.then_some(address.ip)
}

/// 서비스 주소가 지금 접속 주소와 다르면 바꿀 주소. 운영자가 정한 값이면 묻지 않는다.
fn new_base_url(desk: &DeskJson, env: &str, addresses: &[Address]) -> Option<String> {
    if env.is_empty() || !is_ours(desk, env) {
        return None;
    }
    let port = effective_port(desk, env);
    let current = env_file::get(env, "APP_BASE_URL").and_then(split_url);
    let host = if desk.lan {
        // 네트워크가 잠깐 끊긴 것일 수 있으니 주소가 없을 때는 묻지 않는다
        lan_address(desk, addresses)?.to_string()
    } else if current.is_some_and(|(host, p)| is_loopback(host) && p == port) {
        return None;
    } else {
        LOOPBACK.into()
    };
    let url = http_url(&host, port);
    (current != Some((&host, port)) && desk.declined_base_url.as_ref() != Some(&url)).then_some(url)
}

/// `APP_BASE_URL` 이 Desk 나 인스톨러가 넣은 값인지. 아니면 운영자가 정한 값이다.
fn is_ours(desk: &DeskJson, env: &str) -> bool {
    let Some(url) = env_file::get(env, "APP_BASE_URL").filter(|url| !url.is_empty()) else {
        return true;
    };
    desk.base_url.as_deref() == Some(url)
        || split_url(url).is_some_and(|(host, port)| {
            is_loopback(host) && (port == effective_port(desk, env) || Some(port) == env_port(env))
        })
}

fn is_loopback(host: &str) -> bool {
    host == LOOPBACK || host == "localhost"
}

fn http_url(host: &str, port: u16) -> String {
    format!("http://{host}:{port}")
}

/// `http://주소:포트` 를 나눈다. Desk 가 쓰는 꼴이 아니면 `None`.
fn split_url(url: &str) -> Option<(&str, u16)> {
    let (host, port) = url
        .strip_prefix("http://")?
        .trim_end_matches('/')
        .rsplit_once(':')?;
    Some((host, port.parse().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn port_comes_from_desk_json_then_env_then_default() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path(), None);
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        assert!(!is_installed(&paths.data_dir));
        assert_eq!(port(&paths), Ok(DEFAULT_PORT));

        std::fs::write(
            paths.data_dir.join(".env"),
            "APP_NAME=x\nAPP_PORT=\"4100\"\n",
        )
        .unwrap();
        assert!(is_installed(&paths.data_dir));
        assert_eq!(port(&paths), Ok(4100));

        std::fs::write(&paths.desk_json, "\u{feff}{\"port\": 4200, \"lan\": true}").unwrap();
        assert_eq!(port(&paths), Ok(4200));

        std::fs::write(&paths.desk_json, "{port").unwrap();
        assert!(port(&paths).is_err());
    }

    /// 설치된 데이터 디렉터리
    fn installed(env: &str) -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(dir.path(), None);
        std::fs::create_dir_all(&paths.data_dir).unwrap();
        std::fs::write(paths.data_dir.join(".env"), env).unwrap();
        (dir, paths)
    }

    fn env_of(paths: &Paths) -> String {
        std::fs::read_to_string(paths.data_dir.join(".env")).unwrap()
    }

    fn wifi(ip: &str) -> Vec<Address> {
        vec![Address::new(ip.parse().unwrap(), "Wi-Fi", "", true)]
    }

    const ENV: &str = "# 설치됨\nAPP_NAME=\"우리 게시판\"\nAPP_HOST=127.0.0.1\nAPP_PORT=3000\n\
                       APP_BASE_URL=http://127.0.0.1:3000\nJWT_SECRET=a/b+c==\n";

    #[test]
    fn port_change_updates_both_files_and_nothing_else() {
        let (_dir, paths) = installed(ENV);
        std::fs::write(&paths.desk_json, r#"{"lan": true, "later": [1]}"#).unwrap();
        assert_eq!(apply(&paths, Change::Port(3001), &[]), Ok(true));
        assert_eq!(env_of(&paths), ENV.replace("3000", "3001"));
        let desk = std::fs::read_to_string(&paths.desk_json).unwrap();
        let desk: serde_json::Value = serde_json::from_str(&desk).unwrap();
        assert_eq!(desk["port"], 3001);
        assert_eq!(desk["lan"], true);
        assert_eq!(
            desk["later"],
            serde_json::json!([1]),
            "모르는 항목도 남긴다"
        );
        // 같은 값이면 다시 시작하지 않는다
        assert_eq!(apply(&paths, Change::Port(3001), &[]), Ok(false));
        for bad in [0, 80, 6000] {
            assert!(apply(&paths, Change::Port(bad), &[]).is_err(), "{bad}");
        }
        assert_eq!(port(&paths), Ok(3001));
    }

    #[test]
    fn port_can_be_chosen_before_install() {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::new(&dir.path().join("AINoto"), None);
        apply(&paths, Change::Port(3005), &[]).unwrap();
        assert_eq!(port(&paths), Ok(3005));
        assert!(
            !is_installed(&paths.data_dir),
            ".env 를 만들면 설치된 것으로 보인다"
        );
        assert_eq!(
            view(&paths, wifi("192.168.0.5")).unwrap().new_base_url,
            None
        );
    }

    #[test]
    fn service_address_set_by_the_operator_is_kept() {
        for url in [
            "http://board.local:3000",
            "http://192.168.0.9:3000",
            "http://127.0.0.1:8080",
        ] {
            let env = ENV.replace("http://127.0.0.1:3000", url);
            let (_dir, paths) = installed(&env);
            apply(&paths, Change::Port(3001), &[]).unwrap();
            assert_eq!(
                env_of(&paths),
                env.replace("APP_PORT=3000", "APP_PORT=3001")
            );
            apply(&paths, Change::Lan(true), &[]).unwrap();
            let lan = wifi("192.168.0.5");
            let seen = view(&paths, lan.clone()).unwrap();
            assert!(seen.base_url_is_custom);
            assert_eq!(seen.new_base_url, None);
            let forced = Change::BaseUrl("http://192.168.0.5:3001".into());
            assert!(apply(&paths, forced, &lan).is_err());
            assert_eq!(seen.base_url.as_deref(), Some(url));
        }
    }

    #[test]
    fn changed_lan_address_is_asked_once() {
        let (_dir, paths) = installed(ENV);
        let asked = |ip: &str| view(&paths, wifi(ip)).unwrap().new_base_url;
        assert_eq!(asked("192.168.0.5"), None, "허용하기 전에는 묻지 않는다");
        assert_eq!(apply(&paths, Change::Lan(true), &[]), Ok(true));
        let first = asked("192.168.0.5").unwrap();
        assert_eq!(first, "http://192.168.0.5:3000");
        let lan = wifi("192.168.0.5");
        assert_eq!(apply(&paths, Change::BaseUrl(first), &lan), Ok(true));
        assert_eq!(env_of(&paths), ENV.replace("//127.0.0.1", "//192.168.0.5"));
        assert_eq!(asked("192.168.0.5"), None);

        // 공유기가 다른 주소를 줬다
        let next = asked("192.168.0.7").unwrap();
        assert_eq!(view(&paths, vec![]).unwrap().new_base_url, None);
        assert_eq!(apply(&paths, Change::KeepBaseUrl(next), &[]), Ok(false));
        assert_eq!(asked("192.168.0.7"), None);
        assert!(asked("192.168.0.8").is_some());

        // Desk 가 쓴 LAN 주소는 포트를 바꿀 때 함께 바뀐다
        apply(&paths, Change::Port(3002), &[]).unwrap();
        assert!(env_of(&paths).contains("APP_BASE_URL=http://192.168.0.5:3002\n"));
        apply(&paths, Change::Lan(false), &[]).unwrap();
        assert_eq!(
            asked("192.168.0.5").as_deref(),
            Some("http://127.0.0.1:3002")
        );
    }

    #[test]
    fn chosen_address_is_used_while_it_exists() {
        let (_dir, paths) = installed(ENV);
        let mut both = wifi("192.168.0.5");
        both.extend(wifi("10.0.0.5"));
        let url = |found: &[Address]| view(&paths, found.to_vec()).unwrap().url;
        assert_eq!(url(&both), None);
        apply(&paths, Change::Lan(true), &both).unwrap();
        assert_eq!(url(&both).as_deref(), Some("http://192.168.0.5:3000"));
        let ten = Change::Address("10.0.0.5".parse().unwrap());
        assert_eq!(apply(&paths, ten, &both), Ok(false));
        assert_eq!(url(&both).as_deref(), Some("http://10.0.0.5:3000"));
        assert_eq!(url(&both[..1]).as_deref(), Some("http://192.168.0.5:3000"));
    }

    #[test]
    fn broken_desk_json_is_not_overwritten() {
        let (_dir, paths) = installed(ENV);
        std::fs::write(&paths.desk_json, "{port").unwrap();
        assert!(apply(&paths, Change::Lan(true), &[]).is_err());
        assert_eq!(std::fs::read_to_string(&paths.desk_json).unwrap(), "{port");
    }

    #[test]
    fn changes_come_from_the_window_as_json() {
        let change = |json| serde_json::from_str::<Change>(json).unwrap();
        assert_eq!(
            change(r#"{"kind":"port","value":3001}"#),
            Change::Port(3001)
        );
        assert_eq!(
            change(r#"{"kind":"keep_awake","value":true}"#),
            Change::KeepAwake(true)
        );
    }
}
