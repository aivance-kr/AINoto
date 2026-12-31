//! 자식 출력을 날짜별 파일로 남긴다. 이 PC 의 현지 날짜로 나눈다.

use chrono::{Local, NaiveDate};
use std::collections::VecDeque;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const KEEP_DAYS: i64 = 14;
const PREFIX: &str = "server-";
const SUFFIX: &str = ".log";
/// 로그 화면은 마지막 부분만 읽는다. 하루치가 커도 화면이 멈추지 않게 한다.
const TAIL_BYTES: u64 = 256 * 1024;

#[derive(Clone)]
pub struct Logs {
    dir: PathBuf,
    current: Arc<Mutex<Option<(NaiveDate, File)>>>,
}

impl Logs {
    pub fn new(data_dir: &Path) -> Self {
        Self {
            dir: data_dir.join("logs"),
            current: Arc::default(),
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 로그를 못 남겨도 서버 감독은 계속한다.
    pub fn write(&self, line: &str) {
        let _ = self.write_on(Local::now().date_naive(), line);
    }

    /// Desk 가 한 일(켜기·강제 종료 등)을 서버 출력 사이에 남긴다.
    pub fn note(&self, text: &str) {
        self.write(&format!(
            "[desk] {} {text}",
            Local::now().format("%H:%M:%S")
        ));
    }

    fn write_on(&self, today: NaiveDate, line: &str) -> std::io::Result<()> {
        let mut current = self.current.lock().unwrap_or_else(|e| e.into_inner());
        if current.as_ref().is_none_or(|(day, _)| *day != today) {
            std::fs::create_dir_all(&self.dir)?;
            remove_old(&self.dir, today);
            let mut options = OpenOptions::new();
            options.create(true).append(true);
            // 윈도우는 %LOCALAPPDATA% 의 권한(현재 사용자)을 물려받는다
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
            let file = options.open(self.dir.join(format!("{PREFIX}{today}{SUFFIX}")))?;
            *current = Some((today, file));
        }
        let (_, file) = current.as_mut().expect("위에서 열었다");
        // 한 번에 써야 표준 출력과 오류의 줄이 섞이지 않는다
        file.write_all(format!("{}\n", clean(line)).as_bytes())
    }

    /// 자식의 출력이 끝날 때까지 줄 단위로 옮긴다. 깨진 글자가 있어도 멈추지 않는다.
    /// `on_line` 은 가리기 전의 원문을 받는다. 설치 코드를 화면에만 보여 주는 데 쓴다.
    pub fn pump(
        &self,
        stream: impl Read + Send + 'static,
        mut on_line: impl FnMut(&str) + Send + 'static,
    ) {
        let logs = self.clone();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stream);
            let mut buf = Vec::new();
            while matches!(reader.read_until(b'\n', &mut buf), Ok(n) if n > 0) {
                let line = String::from_utf8_lossy(&buf);
                let line = line.trim_end_matches(['\r', '\n']);
                on_line(line);
                logs.write(line);
                buf.clear();
            }
        });
    }

    /// 가장 최근 로그 파일의 마지막 `lines` 줄.
    pub fn tail(&self, lines: usize) -> std::io::Result<String> {
        let Some((_, path)) = files(&self.dir).into_iter().max() else {
            return Ok(String::new());
        };
        let mut file = File::open(path)?;
        let start = file.metadata()?.len().saturating_sub(TAIL_BYTES);
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        // 중간부터 읽었으면 첫 줄은 잘려 있다
        let mut last = VecDeque::new();
        for line in text.lines().skip(usize::from(start > 0)) {
            if last.len() == lines {
                last.pop_front();
            }
            last.push_back(line);
        }
        Ok(Vec::from(last).join("\n"))
    }
}

fn files(dir: &Path) -> Vec<(NaiveDate, PathBuf)> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let day = name.to_str()?.strip_prefix(PREFIX)?.strip_suffix(SUFFIX)?;
            Some((day.parse().ok()?, e.path()))
        })
        .collect()
}

/// 이름이 우리 형식인 파일만 지운다.
fn remove_old(dir: &Path, today: NaiveDate) {
    for (day, path) in files(dir) {
        if (today - day).num_days() >= KEEP_DAYS {
            let _ = std::fs::remove_file(path);
        }
    }
}

const MARK: &str = "설치 코드:";

/// 인스톨러 출력 한 줄에서 설치 코드를 꺼낸다.
pub(crate) fn setup_code(line: &str) -> Option<&str> {
    line.split_once(MARK)?.1.split_whitespace().next()
}

/// 색상 코드를 빼고 설치 코드를 가린다. 파일에도 원문을 남기지 않는다.
fn clean(line: &str) -> String {
    let line = strip_ansi(line);
    match line.find(MARK) {
        Some(i) => format!("{} ********", &line[..i + MARK.len()]),
        None => line,
    }
}

fn strip_ansi(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn day(s: &str) -> NaiveDate {
        s.parse().unwrap()
    }

    #[test]
    fn one_file_per_day_and_old_ones_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let logs = Logs::new(dir.path());
        std::fs::create_dir_all(logs.dir()).unwrap();
        std::fs::write(logs.dir().join("server-memo.log"), "남긴다").unwrap();
        logs.write_on(day("2027-01-01"), "첫날").unwrap();
        logs.write_on(day("2027-01-02"), "둘째 날").unwrap();
        logs.write_on(day("2027-01-15"), "하나\n둘").unwrap();
        logs.write_on(day("2027-01-15"), "셋").unwrap();

        let mut names: Vec<_> = std::fs::read_dir(logs.dir())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(
            names,
            [
                "server-2027-01-02.log",
                "server-2027-01-15.log",
                "server-memo.log"
            ]
        );
        assert_eq!(logs.tail(2).unwrap(), "둘\n셋");
    }

    #[test]
    fn setup_code_and_colors_never_reach_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let logs = Logs::new(dir.path());
        logs.write("  설치 코드: 0123abcd");
        logs.write("\u{1b}[32m INFO\u{1b}[0m 시작");
        assert_eq!(logs.tail(9).unwrap(), "  설치 코드: ********\n INFO 시작");
    }

    #[test]
    fn setup_code_is_read_from_the_installer_output() {
        assert_eq!(setup_code("  설치 코드: 0123abcd\r"), Some("0123abcd"));
        assert_eq!(setup_code("  설치 코드:"), None);
        assert_eq!(setup_code("AINoto 인스톨러: http://127.0.0.1:3000"), None);
    }

    #[test]
    fn tail_of_a_large_file_starts_at_a_whole_line() {
        let dir = tempfile::tempdir().unwrap();
        let logs = Logs::new(dir.path());
        let line = "가".repeat(100);
        for _ in 0..1000 {
            logs.write(&line);
        }
        let tail = logs.tail(5000).unwrap();
        assert!(tail.lines().count() < 1000);
        assert!(tail.lines().all(|l| l == line));
    }

    #[test]
    fn no_log_yet_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(Logs::new(dir.path()).tail(10).unwrap(), "");
    }
}
