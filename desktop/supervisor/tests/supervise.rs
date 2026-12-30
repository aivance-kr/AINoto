//! 실제 자식 프로세스(가짜 서버)로 감독 전체를 확인한다.

use desk_supervisor::{settings::Paths, Config, Program, State, Status, Supervisor, Timing};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);

fn fake_server() -> PathBuf {
    env!("CARGO_BIN_EXE_fake_server").into()
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

struct Desk {
    home: tempfile::TempDir,
    port: u16,
    seen: Arc<Mutex<Vec<State>>>,
    supervisor: Supervisor,
}

fn desk(mode: &str, stop: Duration, unresponsive: Duration) -> Desk {
    let home = tempfile::tempdir().unwrap();
    let port = free_port();
    std::fs::create_dir(home.path().join("data")).unwrap();
    std::fs::write(home.path().join("data/.env"), format!("APP_PORT={port}\n")).unwrap();
    let program = |arg: &str| Program {
        path: fake_server(),
        args: vec![arg.into()],
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    let supervisor = Supervisor::new(
        Config {
            paths: Paths::new(home.path(), None),
            server: program(mode),
            stop_helper: program("ctrl-c"),
            timing: Timing {
                poll: Duration::from_millis(50),
                stop,
                unresponsive,
            },
        },
        move |s: &Status| log.lock().unwrap().push(s.state),
    );
    Desk {
        home,
        port,
        seen,
        supervisor,
    }
}

impl Desk {
    fn wait(&self, what: &str, done: impl Fn(&Status) -> bool) -> Status {
        let start = Instant::now();
        loop {
            let status = self.supervisor.status();
            if done(&status) {
                return status;
            }
            assert!(start.elapsed() < WAIT, "{what}: {status:?}\n{}", self.log());
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn start(&self) -> Status {
        self.supervisor.start();
        self.wait("켜지지 않음", |s| s.state == State::On)
    }

    fn log(&self) -> String {
        self.supervisor.logs().tail(100).unwrap()
    }
}

fn listening(port: u16) -> bool {
    TcpStream::connect(("127.0.0.1", port)).is_ok()
}

#[test]
fn starts_in_the_data_dir_and_stops_gracefully() {
    let desk = desk("serve", WAIT, WAIT);
    assert_eq!(desk.supervisor.status().state, State::Off);
    let on = desk.start();
    assert_eq!(on.port, Some(desk.port));
    // 이미 켜져 있으면 다시 켜도 그대로다
    desk.supervisor.start();
    desk.supervisor.stop();
    desk.wait("꺼지지 않음", |s| s.state == State::Off);
    assert!(!listening(desk.port));

    let log = desk.log();
    let data = desk.home.path().join("data").canonicalize().unwrap();
    let cwd = log.lines().find_map(|l| l.strip_prefix("cwd=")).unwrap();
    assert_eq!(PathBuf::from(cwd).canonicalize().unwrap(), data);
    assert!(log.contains(&format!("listen=127.0.0.1:{}", desk.port)));
    assert_eq!(log.matches("서버 시작").count(), 1, "{log}");
    assert!(log.contains("서버 정상 종료"), "{log}");
    use State::*;
    assert_eq!(*desk.seen.lock().unwrap(), [Starting, On, Stopping, Off]);
}

#[test]
fn killed_server_comes_back() {
    let desk = desk("serve", WAIT, WAIT);
    let first = desk.start().pid.unwrap();
    kill(first);
    let again = desk.wait("다시 켜지지 않음", |s| {
        s.state == State::On && s.pid != Some(first)
    });
    assert_eq!(again.port, Some(desk.port));
}

#[test]
fn shutdown_leaves_no_server_even_if_it_ignores_the_signal() {
    let desk = desk("stubborn", Duration::from_secs(1), WAIT);
    desk.start();
    desk.supervisor.shutdown();
    assert!(!listening(desk.port));
    assert!(desk.log().contains("강제 종료"), "{}", desk.log());
}

#[test]
fn repeated_crash_gives_up_and_points_to_the_log() {
    let desk = desk("crash", WAIT, WAIT);
    desk.supervisor.start();
    let status = desk.wait("포기하지 않음", |s| s.state == State::Error);
    assert!(!status.active);
    assert!(status.message.contains("로그"), "{}", status.message);
    let log = desk.log();
    assert_eq!(log.matches("서버 시작").count(), 5, "{log}");
    assert!(!log.contains("deadbeef"), "{log}");
}

#[test]
fn stop_cancels_a_pending_restart() {
    let desk = desk("crash", WAIT, WAIT);
    desk.supervisor.start();
    desk.wait("재시작 대기 아님", |s| {
        s.active && s.message.contains("다시 시작")
    });
    desk.supervisor.stop();
    desk.wait("꺼지지 않음", |s| s.state == State::Off);
    let before = desk.log().matches("서버 시작").count();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(desk.log().matches("서버 시작").count(), before);
}

#[test]
fn unready_server_is_an_error_until_it_recovers() {
    let desk = desk("serve", WAIT, Duration::from_millis(300));
    let pid = desk.start().pid;
    let flag = desk.home.path().join("data/unready");
    std::fs::write(&flag, "").unwrap();
    let status = desk.wait("오류가 아님", |s| s.state == State::Error);
    assert!(status.active);
    std::fs::remove_file(&flag).unwrap();
    // 응답이 없다고 재시작하지는 않는다
    assert_eq!(desk.wait("회복 안 됨", |s| s.state == State::On).pid, pid);
}

#[test]
fn another_program_on_the_port_is_reported() {
    let desk = desk("serve", WAIT, WAIT);
    let _other = TcpListener::bind(("127.0.0.1", desk.port)).unwrap();
    desk.supervisor.start();
    let status = desk.wait("오류가 아님", |s| s.state == State::Error);
    assert!(status.message.contains(&desk.port.to_string()));
}

#[test]
fn without_env_file_it_is_not_installed_and_does_not_start() {
    let desk = desk("serve", WAIT, WAIT);
    std::fs::remove_file(desk.home.path().join("data/.env")).unwrap();
    desk.wait("설치 전이 아님", |s| s.state == State::NotInstalled);
    desk.supervisor.start();
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(desk.supervisor.status().state, State::NotInstalled);
    assert!(!listening(desk.port));
}

/// 설치된 진짜 서버로 켜기 → 강제 종료 → 자동 재시작 → 정상 종료를 확인한다.
/// `scripts/desk-smoke.py` 가 설치를 마친 뒤 두 환경변수를 넣어 부른다.
#[test]
#[ignore = "설치된 서버가 필요하다"]
fn real_server_restarts_and_stops_gracefully() {
    let dir = |key| PathBuf::from(std::env::var_os(key).expect(key));
    let home = tempfile::tempdir().unwrap();
    let port = free_port();
    std::fs::write(
        home.path().join("desk.json"),
        format!("{{\"port\":{port}}}"),
    )
    .unwrap();
    let supervisor = Supervisor::new(
        Config {
            paths: Paths::new(home.path(), Some(dir("AINOTO_DESK_DATA_DIR"))),
            server: Program {
                path: dir("AINOTO_DESK_BIN_DIR")
                    .join(format!("ainoto{}", std::env::consts::EXE_SUFFIX)),
                args: vec![],
            },
            stop_helper: Program {
                path: fake_server(),
                args: vec!["ctrl-c".into()],
            },
            timing: Timing::default(),
        },
        |_| {},
    );
    let desk = Desk {
        home,
        port,
        seen: Arc::default(),
        supervisor,
    };
    let first = desk.start().pid.unwrap();
    kill(first);
    desk.wait("다시 켜지지 않음", |s| {
        s.state == State::On && s.pid != Some(first)
    });
    desk.supervisor.shutdown();
    assert!(!listening(port));
    assert!(desk.log().contains("서버 정상 종료"), "{}", desk.log());
}

/// Desk 가 죽으면 윈도우의 Job Object 가 서버도 끝낸다.
#[cfg(windows)]
#[test]
fn server_dies_with_a_crashed_desk() {
    let desk = desk("serve", WAIT, WAIT);
    let status = std::process::Command::new(fake_server())
        .arg("host")
        .arg(desk.home.path())
        .status()
        .unwrap();
    assert!(!status.success());
    // 서버가 떴던 것은 로그로 확인한다
    assert!(desk.log().contains("listen="), "{}", desk.log());
    let start = Instant::now();
    while listening(desk.port) {
        assert!(start.elapsed() < WAIT, "서버가 남아 있음");
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn kill(pid: u32) {
    let pid = pid.to_string();
    let (program, args) = if cfg!(windows) {
        ("taskkill", vec!["/F", "/PID", &pid])
    } else {
        ("kill", vec!["-9", &pid])
    };
    let status = std::process::Command::new(program).args(args).status();
    assert!(status.unwrap().success());
}
