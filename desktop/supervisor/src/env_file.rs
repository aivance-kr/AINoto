//! `.env` 의 값 몇 개만 읽고 고친다. 나머지 줄·주석·줄바꿈은 그대로 둔다.

use std::io::Write;
use std::ops::Range;
use std::path::Path;

/// 서버(dotenvy)처럼 같은 키가 여러 번 나오면 처음 값을 쓴다.
pub fn get<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    spans(text, key).next().map(|span| unquote(&text[span]))
}

/// 값만 바꾼다. 없는 키는 끝에 덧붙인다. `value` 는 따옴표가 필요 없는 값이어야 한다.
pub fn set(text: &str, key: &str, value: &str) -> String {
    let spans: Vec<_> = spans(text, key).collect();
    let mut out = text.to_string();
    for span in spans.iter().rev() {
        out.replace_range(span.clone(), value);
    }
    if spans.is_empty() {
        let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
        if !out.is_empty() && !out.ends_with('\n') {
            out.push_str(newline);
        }
        out.push_str(&format!("{key}={value}{newline}"));
    }
    out
}

/// `key` 의 값이 있는 자리(따옴표 포함, 뒤의 주석 제외)
fn spans<'a>(text: &'a str, key: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
    let mut next = 0;
    text.split_inclusive('\n').filter_map(move |line| {
        let start = next;
        next += line.len();
        let (name, value) = line.split_once('=')?;
        let name = name.trim();
        let name = name.strip_prefix("export ").unwrap_or(name).trim_start();
        if name != key {
            return None;
        }
        let trimmed = value.trim_start_matches([' ', '\t']);
        let from = start + line.len() - trimmed.len();
        let quoted = trimmed
            .chars()
            .next()
            .filter(|c| matches!(c, '"' | '\''))
            .and_then(|q| trimmed[1..].find(q))
            .map(|end| end + 2);
        let len =
            quoted.unwrap_or_else(|| trimmed.find(char::is_whitespace).unwrap_or(trimmed.len()));
        Some(from..from + len)
    })
}

fn unquote(value: &str) -> &str {
    ['"', '\'']
        .iter()
        .find_map(|q| value.strip_prefix(*q)?.strip_suffix(*q))
        .unwrap_or(value)
}

/// 옆에 다 쓴 뒤 바꿔 끼워, 도중에 꺼져도 반쯤 쓰인 파일이 남지 않게 한다.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".desk-tmp");
    let tmp = path.with_file_name(name);
    let result = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        // 비밀값이 든 파일이다. 내용을 쓰기 전에 원래 권한부터 맞춘다
        if let Ok(meta) = std::fs::metadata(path) {
            std::fs::set_permissions(&tmp, meta.permissions())?;
        }
        file.write_all(text.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_value_changes() {
        let env =
            "# APP_PORT=1\r\nAPP_NAME=\"우리 = 게시판\"\r\nexport APP_PORT = \"3000\"  # 포트\r\n\
                   MY_APP_PORT=5\r\nJWT_SECRET=a/b+c==\r\nAPP_PORT=9";
        assert_eq!(get(env, "APP_PORT"), Some("3000"));
        assert_eq!(get(env, "JWT_SECRET"), Some("a/b+c=="));
        assert_eq!(get(env, "NOPE"), None);
        assert_eq!(
            set(env, "APP_PORT", "4100"),
            env.replace("\"3000\"", "4100")
                .replace("PORT=9", "PORT=4100")
        );
    }

    #[test]
    fn missing_key_is_appended() {
        assert_eq!(set("A=1", "B", "2"), "A=1\nB=2\n");
        assert_eq!(set("A=1\r\n", "B", "2"), "A=1\r\nB=2\r\n");
        // 빈 값도 있는 키다
        assert_eq!(get("B=\nA=1\n", "B"), Some(""));
        assert_eq!(set("B=\nA=1\n", "B", "2"), "B=2\nA=1\n");
    }

    #[test]
    fn write_replaces_the_file_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new/.env");
        write_atomic(&path, "A=1\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let private = std::fs::Permissions::from_mode(0o600);
            std::fs::set_permissions(&path, private).unwrap();
        }
        write_atomic(&path, "A=2\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "A=2\n");
        assert_eq!(
            std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
            1
        );
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }
}
