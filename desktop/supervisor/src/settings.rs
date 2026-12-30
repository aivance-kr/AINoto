//! 데이터 위치와 포트. Desk 설정은 `desk.json`, 게시판 설정은 데이터 디렉터리의 `.env` 가 맡는다.

use std::path::{Path, PathBuf};

pub const DEFAULT_PORT: u16 = 3000;

#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
struct DeskJson {
    port: Option<u16>,
}

/// `home` 은 `%LOCALAPPDATA%\AINoto`.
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

/// `desk.json` → `.env` 의 `APP_PORT` → 3000. 파일이 깨졌으면 오류를 알려 엉뚱한 포트로 켜지 않는다.
pub fn port(paths: &Paths) -> Result<u16, String> {
    match std::fs::read_to_string(&paths.desk_json) {
        Ok(text) => {
            let desk: DeskJson = serde_json::from_str(text.trim_start_matches('\u{feff}'))
                .map_err(|e| format!("desk.json 을 읽을 수 없습니다: {e}"))?;
            if let Some(port) = desk.port.filter(|p| *p != 0) {
                return Ok(port);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("desk.json 을 읽을 수 없습니다: {e}")),
    }
    let env = std::fs::read_to_string(paths.data_dir.join(".env")).unwrap_or_default();
    Ok(env_port(&env).unwrap_or(DEFAULT_PORT))
}

fn env_port(env: &str) -> Option<u16> {
    env.lines()
        .filter_map(|l| l.trim().strip_prefix("APP_PORT="))
        .next_back()?
        .trim()
        .trim_matches(['"', '\''])
        .parse()
        .ok()
        .filter(|p| *p != 0)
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
}
