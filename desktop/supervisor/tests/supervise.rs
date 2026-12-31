//! 실제 자식 프로세스(가짜 서버)로 감독 전체를 확인한다.

use desk_supervisor::settings::{Change, Paths};
use desk_supervisor::{backup, Config, Program, State, Status, Supervisor, Timing};
use std::io::{Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

const WAIT: Duration = Duration::from_secs(20);

fn fake_server() -> PathBuf {
    env!("CARGO_BIN_EXE_fake_server").into()
}

/// OS 가 나가는 연결에 나눠 주는 범위(리눅스 32768~, 윈도우·macOS 49152~) 밖에서 고른다.
/// 윈도우는 그 범위를 차례로 나눠 줘서, Desk 가 권한 바로 다음 포트를 다른 연결이 먼저 가져갈 수 있다.
fn free_port() -> u16 {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    (0..1000)
        .map(|_| {
            // 다음 포트를 권하는 테스트끼리 겹치지 않게 10 씩 띄운다
            let step = NEXT.fetch_add(1, Ordering::Relaxed);
            20000 + ((std::process::id() + step) % 1000 * 10) as u16
        })
        .find(|port| TcpListener::bind(("127.0.0.1", *port)).is_ok())
        .expect("빈 포트가 없음")
}

/// 테스트를 하나씩 돌린다. macOS 는 소켓을 만든 뒤에야 상속을 막을 수 있어, 동시에 돌리면
/// 포트를 확인하던 소켓을 다른 테스트의 자식이 물려받아 붙들 수 있다. Desk 는 하나만 떠서 해당 없다.
static TURN: Mutex<()> = Mutex::new(());

fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

struct Desk {
    home: tempfile::TempDir,
    port: u16,
    seen: Arc<Mutex<Vec<State>>>,
    supervisor: Supervisor,
    // 자식이 끝난 뒤에 넘기도록 마지막에 둔다
    _turn: MutexGuard<'static, ()>,
}

fn desk(mode: &str, stop: Duration, unresponsive: Duration) -> Desk {
    let turn = turn();
    let home = tempfile::tempdir().unwrap();
    let port = free_port();
    std::fs::create_dir(home.path().join("data")).unwrap();
    std::fs::write(home.path().join("data/.env"), format!("APP_PORT={port}\n")).unwrap();
    fake_desk(turn, home, port, mode, "install", stop, unresponsive)
}

/// 데이터 디렉터리도 없는 첫 실행
fn new_desk(installer: &str, unresponsive: Duration) -> Desk {
    let turn = turn();
    let home = tempfile::tempdir().unwrap();
    let port = free_port();
    write_port(&home, port);
    fake_desk(turn, home, port, "serve", installer, WAIT, unresponsive)
}

fn write_port(home: &tempfile::TempDir, port: u16) {
    let json = format!("{{\"port\":{port}}}");
    std::fs::write(home.path().join("desk.json"), json).unwrap();
}

fn fake_desk(
    turn: MutexGuard<'static, ()>,
    home: tempfile::TempDir,
    port: u16,
    mode: &str,
    installer: &str,
    stop: Duration,
    unresponsive: Duration,
) -> Desk {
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
            installer: program(installer),
            restore: program("restore"),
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
        _turn: turn,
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

    fn start_install(&self) -> Status {
        self.supervisor.start();
        self.wait("설치 코드가 없음", |s| s.setup_code.is_some())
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
fn first_run_installs_then_starts_the_server() {
    let desk = new_desk("install", WAIT);
    let before = desk.supervisor.status();
    assert_eq!(before.state, State::NotInstalled);
    assert!(!before.installed);
    std::thread::sleep(Duration::from_millis(200));
    assert!(
        !listening(desk.port),
        "누르기 전에는 설치를 시작하지 않는다"
    );

    let installing = desk.start_install();
    assert_eq!(installing.state, State::Installing);
    assert_eq!(installing.port, Some(desk.port));
    assert_eq!(installing.setup_code.as_deref(), Some("feedc0de"));
    // 설치 중에 다시 눌러도 그대로다
    desk.supervisor.start();
    send(desk.port, b"install");

    let on = desk.wait("켜지지 않음", |s| s.state == State::On);
    assert!(on.installed && on.just_installed);
    assert_eq!(on.setup_code, None);
    let log = desk.log();
    let args = format!("args=--desktop --host 127.0.0.1 --port {}", desk.port);
    assert!(log.contains(&args), "{log}");
    assert!(!log.contains("feedc0de"), "{log}");
    assert_eq!(log.matches("설치 시작").count(), 1, "{log}");
    use State::*;
    let mut seen = desk.seen.lock().unwrap().clone();
    seen.dedup();
    assert_eq!(seen, [Installing, Starting, On]);

    desk.supervisor.stop();
    let off = desk.wait("꺼지지 않음", |s| s.state == State::Off);
    assert!(!off.just_installed, "첫 로그인 안내는 한 번만 한다");
}

#[test]
fn server_starts_even_if_the_installer_does_not_exit() {
    let desk = new_desk("install-stuck", WAIT);
    desk.start_install();
    send(desk.port, b"install");
    let on = desk.wait("켜지지 않음", |s| s.state == State::On);
    assert!(on.just_installed);
}

#[test]
fn cancelled_install_can_be_started_again() {
    let desk = new_desk("install", WAIT);
    desk.start_install();
    desk.supervisor.stop();
    let status = desk.wait("설치 전이 아님", |s| s.state == State::NotInstalled);
    assert!(!status.active);
    assert_eq!(status.setup_code, None);
    assert!(!listening(desk.port));
    desk.start_install();
}

#[test]
fn installer_that_ends_early_is_reported_and_not_retried() {
    let desk = new_desk("crash", WAIT);
    desk.supervisor.start();
    let status = desk.wait("오류가 아님", |s| s.state == State::Error);
    assert!(!status.active && !status.installed);
    assert!(status.message.contains("로그"), "{}", status.message);
    std::thread::sleep(Duration::from_millis(300));
    let log = desk.log();
    assert_eq!(log.matches("설치 시작").count(), 1, "{log}");
    assert!(!log.contains("deadbeef"), "{log}");
}

#[test]
fn silent_installer_is_an_error_but_can_be_cancelled() {
    // 코드를 출력하지 않는 프로그램으로 대신한다
    let desk = new_desk("silent", Duration::from_millis(300));
    desk.supervisor.start();
    assert!(desk.wait("오류가 아님", |s| s.state == State::Error).active);
    desk.supervisor.stop();
    desk.wait("설치 전이 아님", |s| s.state == State::NotInstalled);
}

#[test]
fn port_in_use_is_replaced_by_the_suggested_one_and_kept() {
    let desk = new_desk("install", WAIT);
    let _other = TcpListener::bind(("127.0.0.1", desk.port)).unwrap();
    desk.supervisor.start();
    let status = desk.wait("오류가 아님", |s| s.state == State::Error);
    assert!(status.message.contains(&desk.port.to_string()));
    let port = status.suggested_port.unwrap();
    assert_ne!(port, desk.port);

    desk.supervisor.change(Change::Port(port)).unwrap();
    assert_eq!(desk.supervisor.status().state, State::NotInstalled);
    assert_eq!(desk.start_install().port, Some(port));
    let busy = desk.supervisor.change(Change::Port(port + 1));
    assert!(busy.unwrap_err().contains("설치"));
    send(port, b"install");
    let on = desk.wait("켜지지 않음", |s| s.state == State::On);
    assert_eq!((on.port, on.suggested_port), (Some(port), None));
    desk.supervisor.stop();
    desk.wait("꺼지지 않음", |s| s.state == State::Off);
    assert_eq!(desk.start().port, Some(port));
}

#[test]
fn port_change_restarts_a_running_server() {
    let desk = desk("serve", WAIT, WAIT);
    let first = desk.start().pid;
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let taken = other.local_addr().unwrap().port();
    assert!(desk.supervisor.change(Change::Port(taken)).is_err());
    assert_eq!(desk.supervisor.status().pid, first, "거절하면 그대로 둔다");
    drop(other);

    let port = free_port();
    desk.supervisor.change(Change::Port(port)).unwrap();
    desk.wait("새 포트로 켜지지 않음", |s| {
        s.state == State::On && s.port == Some(port)
    });
    assert!(!listening(desk.port) && listening(port));
    let env = std::fs::read_to_string(desk.home.path().join("data/.env")).unwrap();
    assert_eq!(
        env,
        format!("APP_PORT={port}\nAPP_BASE_URL=http://127.0.0.1:{port}\n")
    );
}

#[test]
fn only_an_allowed_lan_can_connect() {
    let desk = desk("serve", WAIT, WAIT);
    let first = desk.start().pid;
    let from_lan = || {
        let addr = SocketAddr::from((lan_address()?, desk.port));
        Some(TcpStream::connect_timeout(&addr, Duration::from_secs(2)).is_ok())
    };
    if from_lan().is_none() {
        eprintln!("LAN 주소가 없어 외부 접속은 확인하지 못함");
    }
    assert_ne!(from_lan(), Some(true));

    desk.supervisor.change(Change::Lan(true)).unwrap();
    let second = desk.wait("다시 켜지지 않음", |s| {
        s.state == State::On && s.pid != first
    });
    assert!(desk
        .log()
        .contains(&format!("listen=0.0.0.0:{}", desk.port)));
    assert_ne!(from_lan(), Some(false));

    desk.supervisor.change(Change::Lan(false)).unwrap();
    desk.wait("다시 켜지지 않음", |s| {
        s.state == State::On && s.pid != second.pid
    });
    assert_ne!(from_lan(), Some(true));
}

#[test]
fn sleep_is_held_off_only_while_the_server_runs() {
    let desk = desk("serve", WAIT, WAIT);
    let pid = desk.start().pid;
    assert!(!desk.supervisor.status().awake);
    desk.supervisor.change(Change::KeepAwake(true)).unwrap();
    let on = desk.wait("절전을 막지 않음", |s| s.awake);
    assert_eq!(on.pid, pid, "서버를 다시 시작할 일이 아니다");
    desk.supervisor.stop();
    desk.wait("꺼지지 않음", |s| s.state == State::Off && !s.awake);
    desk.start();
    desk.wait("다시 켰을 때 절전을 막지 않음", |s| s.awake);
}

/// 가짜 복원 프로그램은 파일의 내용대로 움직인다.
fn zip(desk: &Desk, kind: &str) -> PathBuf {
    let path = desk.home.path().join("백 업.zip");
    std::fs::write(&path, kind).unwrap();
    path
}

#[test]
fn restore_stops_the_server_then_restores_verifies_and_starts_again() {
    let desk = desk("serve", WAIT, WAIT);
    let first = desk.start().pid;
    desk.supervisor.restore(zip(&desk, "ok")).unwrap();
    let on = desk.wait("복원 뒤 켜지지 않음", |s| {
        s.state == State::On && s.pid != first
    });
    assert_eq!(on.restored.as_deref(), Some("백 업.zip"));
    let log = desk.log();
    let order = [
        "서버 정상 종료",
        "restored --yes",
        "restored --verify",
        "서버 시작",
    ];
    let mut rest = log.as_str();
    for step in order {
        let at = rest.find(step).unwrap_or_else(|| panic!("{step}: {log}"));
        rest = &rest[at + step.len()..];
    }
    use State::*;
    let mut seen = desk.seen.lock().unwrap().clone();
    seen.dedup();
    assert_eq!(seen, [Starting, On, Restoring, Starting, On]);
    // 끄면 결과 안내도 지운다
    desk.supervisor.stop();
    desk.wait("안내가 남음", |s| {
        s.state == Off && s.restored.is_none()
    });
}

#[test]
fn nothing_starts_or_stops_the_server_during_a_restore() {
    let desk = desk("serve", WAIT, WAIT);
    // 자동 재시작을 기다리는 중이어도 복원이 끼어들면 켜지지 않는다
    kill(desk.start().pid.unwrap());
    desk.wait("재시작을 기다리지 않음", |s| {
        s.state == State::Starting
    });
    desk.supervisor.restore(zip(&desk, "slow")).unwrap();
    desk.supervisor.start();
    desk.supervisor.stop();
    let again = desk.supervisor.restore(zip(&desk, "slow"));
    assert!(again.is_err());
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(3) {
        let status = desk.supervisor.status();
        assert_eq!(status.state, State::Restoring);
        assert!(status.active);
        assert!(!listening(desk.port));
        std::thread::sleep(Duration::from_millis(50));
    }
    std::fs::write(desk.home.path().join("data/go"), "").unwrap();
    desk.wait("복원 뒤 켜지지 않음", |s| s.state == State::On);
}

#[test]
fn failed_restore_names_the_step_and_the_log_and_stays_off() {
    let desk = desk("serve", WAIT, WAIT);
    let logs = desk.home.path().join("data").join("logs");
    for (kind, step) in [("bad", "되돌리기"), ("differs", "대조")] {
        desk.start();
        desk.supervisor.restore(zip(&desk, kind)).unwrap();
        let failed = desk.wait("실패하지 않음", |s| s.state == State::Error);
        assert!(!failed.active && failed.restored.is_none());
        assert!(failed.message.contains(step), "{}", failed.message);
        assert!(
            failed.message.contains(&logs.display().to_string()),
            "{}",
            failed.message
        );
        assert!(!listening(desk.port));
    }
    assert!(!desk.log().contains("restored --verify"));
}

#[test]
fn restore_is_refused_before_anything_is_touched() {
    let running = desk("serve", WAIT, WAIT);
    let pid = running.start().pid;
    let missing = running.home.path().join("없음.zip");
    assert!(running.supervisor.restore(missing).is_err());
    let status = running.supervisor.status();
    assert_eq!((status.state, status.pid), (State::On, pid));
    drop(running);

    let desk = new_desk("install", WAIT);
    let file = zip(&desk, "ok");
    assert!(desk.supervisor.restore(file.clone()).is_err());
    assert_eq!(desk.supervisor.status().state, State::NotInstalled);
    desk.start_install();
    assert!(desk.supervisor.restore(file).is_err());
    assert_eq!(desk.supervisor.status().state, State::Installing);
}

#[test]
fn shutdown_lets_a_running_restore_finish() {
    let desk = desk("serve", WAIT, WAIT);
    desk.supervisor.restore(zip(&desk, "slow")).unwrap();
    let go = desk.home.path().join("data/go");
    std::thread::scope(|scope| {
        let quit = scope.spawn(|| desk.supervisor.shutdown());
        std::thread::sleep(Duration::from_millis(500));
        assert!(!quit.is_finished());
        std::fs::write(go, "").unwrap();
    });
    assert!(desk.log().contains("restored --yes"), "{}", desk.log());
    assert!(!listening(desk.port));
}

const LOCAL: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

fn send(port: u16, request: &[u8]) -> String {
    send_to(LOCAL, port, request)
}

fn send_to(ip: IpAddr, port: u16, request: &[u8]) -> String {
    let mut stream = TcpStream::connect((ip, port)).unwrap();
    stream.write_all(request).unwrap();
    let mut response = Vec::new();
    // 가짜 인스톨러는 응답 없이 끊는다
    let _ = stream.set_read_timeout(Some(WAIT));
    let _ = stream.read_to_end(&mut response);
    String::from_utf8_lossy(&response).into_owned()
}

fn http(port: u16, method: &str, path: &str, body: &str) -> String {
    http_to(LOCAL, port, method, path, body)
}

fn http_to(ip: IpAddr, port: u16, method: &str, path: &str, body: &str) -> String {
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {ip}:{port}\r\nConnection: close\r\n\
         Content-Type: application/x-www-form-urlencoded\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    send_to(ip, port, request.as_bytes())
}

/// 이 PC 의 LAN 주소. UDP 는 연결만으로는 아무것도 보내지 않는다.
fn lan_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    Some(socket.local_addr().ok()?.ip()).filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

/// 빈 데이터 디렉터리에서 진짜 인스톨러로 설치하고 운영자 로그인 화면까지 간다.
/// `scripts/desk-smoke.py` 가 부른다. 실행 파일 위치만 쓰고 데이터는 새로 만든다.
#[test]
#[ignore = "인스톨러와 서버 실행 파일이 필요하다"]
fn real_first_run_reaches_the_operator_login() {
    let turn = turn();
    let home = tempfile::tempdir().unwrap();
    let port = free_port();
    write_port(&home, port);
    let desk = real_desk(turn, home, port, None);
    assert_eq!(desk.supervisor.status().state, State::NotInstalled);
    let code = desk.start_install().setup_code.unwrap();

    match lan_address() {
        Some(ip) => {
            let addr = SocketAddr::from((ip, port));
            let lan = TcpStream::connect_timeout(&addr, Duration::from_secs(2));
            assert!(lan.is_err(), "설치 중에 {addr} 로 접속됨");
        }
        None => eprintln!("LAN 주소가 없어 외부 접속 차단은 확인하지 못함"),
    }
    let form = http(port, "GET", "/setup", "");
    assert!(
        form.contains(&format!("http:&#x2f;&#x2f;127.0.0.1:{port}")),
        "{form}"
    );

    // 브라우저가 미리 열어 둔 연결이 있어도 끝나야 한다
    let _idle = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let on = submit_setup(&desk, &code);
    assert!(on.just_installed);
    let login = http(port, "GET", "/admin/login", "");
    assert!(login.starts_with("HTTP/1.1 200"), "{login}");
    let env = std::fs::read_to_string(desk.home.path().join("data/.env")).unwrap();
    assert!(env.contains("APP_ENV=desktop") && env.contains("APP_HOST=127.0.0.1"));
    assert!(!desk.log().contains(&code), "설치 코드가 로그에 남음");
    desk.supervisor.shutdown();
    assert!(!listening(port));
}

/// 설치 화면에 보이는 값만 보내고 서버가 켜지기를 기다린다.
fn submit_setup(desk: &Desk, code: &str) -> Status {
    let port = desk.port;
    let body = format!(
        "code={code}&app_name=Desk&base_url=http://127.0.0.1:{port}&board_name=Talk\
         &admin_email=admin%40example.com&admin_password=password1\
         &admin_password_confirm=password1&mail_driver="
    );
    let done = http(port, "POST", "/setup", &body);
    assert!(done.starts_with("HTTP/1.1 200"), "{done}");
    desk.wait("켜지지 않음", |s| s.state == State::On)
}

/// 쿠키를 지키는 브라우저 흉내
struct Browser {
    port: u16,
    cookies: std::collections::BTreeMap<String, String>,
}

impl Browser {
    fn request(&mut self, head: &str, body: &str) -> String {
        let cookies: Vec<_> = self
            .cookies
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        let request = format!(
            "{head}\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\nCookie: {}\r\nContent-Length: {}\r\n\r\n{body}",
            self.port,
            cookies.join("; "),
            body.len()
        );
        let response = send(self.port, request.as_bytes());
        let headers = response.split("\r\n\r\n").next().unwrap();
        for line in headers.lines() {
            let Some((name, value)) = line.split_once(": ") else {
                continue;
            };
            if name.eq_ignore_ascii_case("set-cookie") {
                let pair = value.split(';').next().unwrap();
                let (k, v) = pair.split_once('=').unwrap();
                self.cookies.insert(k.into(), v.into());
            }
        }
        response
    }

    fn get(&mut self, path: &str) -> String {
        self.request(&format!("GET {path} HTTP/1.1"), "")
    }

    /// `page` 의 폼에 있는 CSRF 토큰을 넣어 보내고 옮겨 갈 주소를 돌려준다.
    fn post(&mut self, page: &str, path: &str, fields: &[(&str, &str)]) -> String {
        let form = self.get(page);
        let (_, rest) = form
            .split_once("name=\"_csrf_token\" value=\"")
            .unwrap_or_else(|| panic!("{page} 에 토큰이 없음: {form}"));
        let token = rest.split('"').next().unwrap();
        let mut body = String::new();
        for (name, value) in fields.iter().chain([&("_csrf_token", token)]) {
            body += &format!(
                "--desk\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
            );
        }
        body += "--desk--\r\n";
        let head =
            format!("POST {path} HTTP/1.1\r\nContent-Type: multipart/form-data; boundary=desk");
        let response = self.request(&head, &body);
        response
            .lines()
            .find_map(|l| {
                let (name, value) = l.split_once(": ")?;
                name.eq_ignore_ascii_case("location")
                    .then(|| value.to_string())
            })
            .unwrap_or_else(|| panic!("{path}: {response}"))
    }
}

/// 글 작성 → 백업 → 글 삭제 → 복원 → 글 복구. 한글과 공백이 있는 경로에서 한다.
#[test]
#[ignore = "인스톨러·서버·복원 실행 파일이 필요하다"]
fn real_backup_brings_back_a_deleted_post() {
    let turn = turn();
    let home = tempfile::Builder::new()
        .prefix("홍 길동-")
        .tempdir()
        .unwrap();
    let port = free_port();
    write_port(&home, port);
    let desk = real_desk(turn, home, port, None);
    let code = desk.start_install().setup_code.unwrap();
    submit_setup(&desk, &code);

    let mut browser = Browser {
        port,
        cookies: Default::default(),
    };
    let login = [("email", "admin@example.com"), ("password", "password1")];
    // 운영자 화면과 게시판은 따로 로그인한다
    for page in ["/admin/login", "/login"] {
        browser.post(page, page, &login);
    }
    let write = "/b/free/write";
    let fields = [("title", "desk-restore-post"), ("content", "hello")];
    browser.post(write, write, &fields);
    // 새로 설치한 게시판의 첫 글이다
    let post = "/b/free/1";
    let shown = |page: &str| page.starts_with("HTTP/1.1 200") && page.contains("desk-restore-post");
    assert!(shown(&browser.get(post)), "{post}");

    browser.post("/admin/backups", "/admin/backups", &[]);
    let data = desk.supervisor.data_dir().to_path_buf();
    let start = Instant::now();
    let latest = loop {
        if let Some(zip) = backup::latest(&data) {
            break zip;
        }
        assert!(start.elapsed() < WAIT, "백업이 없음: {}", desk.log());
        std::thread::sleep(Duration::from_millis(100));
    };
    let usb = desk.home.path().join("외장 디스크.zip");
    backup::copy(&latest, &usb).unwrap();

    browser.post(post, &format!("{post}/delete"), &[]);
    assert!(!shown(&browser.get(post)));

    // 손상된 파일로는 실패한 단계를 알리고, 다시 켜면 데이터는 그대로다
    desk.supervisor.restore(zip(&desk, "broken")).unwrap();
    let failed = desk.wait("실패하지 않음", |s| s.state == State::Error);
    assert!(failed.message.contains("되돌리기"), "{}", failed.message);
    assert!(!listening(port));
    desk.start();
    assert!(!shown(&browser.get(post)));

    desk.supervisor.restore(usb).unwrap();
    desk.wait("복원 뒤 켜지지 않음", |s| {
        s.state == State::On && s.restored.is_some()
    });
    assert!(shown(&browser.get(post)), "{}", desk.log());
    assert!(desk.log().contains("백업과 일치"), "{}", desk.log());
}

/// 진짜 실행 파일을 쓰는 Desk. 위치는 `scripts/desk-smoke.py` 가 환경변수로 알려 준다.
fn real_desk(
    turn: MutexGuard<'static, ()>,
    home: tempfile::TempDir,
    port: u16,
    data_dir: Option<PathBuf>,
) -> Desk {
    let bin = |name: &str| Program {
        path: env_dir("AINOTO_DESK_BIN_DIR")
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX)),
        args: vec![],
    };
    let supervisor = Supervisor::new(
        Config {
            paths: Paths::new(home.path(), data_dir),
            server: bin("ainoto"),
            installer: bin("ainoto-install"),
            restore: bin("ainoto-restore"),
            stop_helper: Program {
                path: fake_server(),
                args: vec!["ctrl-c".into()],
            },
            timing: Timing::default(),
        },
        |_| {},
    );
    Desk {
        home,
        port,
        seen: Arc::default(),
        supervisor,
        _turn: turn,
    }
}

fn env_dir(key: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(key).expect(key))
}

/// 설치된 진짜 서버로 켜기 → 강제 종료 → 자동 재시작 → 정상 종료를 확인한다.
/// `scripts/desk-smoke.py` 가 설치를 마친 뒤 두 환경변수를 넣어 부른다.
#[test]
#[ignore = "설치된 서버가 필요하다"]
fn real_server_restarts_and_stops_gracefully() {
    let turn = turn();
    let home = tempfile::tempdir().unwrap();
    let port = free_port();
    write_port(&home, port);
    let desk = real_desk(turn, home, port, Some(env_dir("AINOTO_DESK_DATA_DIR")));
    let first = desk.start().pid.unwrap();
    kill(first);
    let second = desk.wait("다시 켜지지 않음", |s| {
        s.state == State::On && s.pid != Some(first)
    });
    desk.supervisor.change(Change::Lan(true)).unwrap();
    desk.wait("LAN 허용 뒤 켜지지 않음", |s| {
        s.state == State::On && s.pid != second.pid
    });
    match lan_address() {
        Some(ip) => {
            let login = http_to(ip, port, "GET", "/admin/login", "");
            assert!(login.starts_with("HTTP/1.1 200"), "{login}");
        }
        None => eprintln!("LAN 주소가 없어 다른 기기의 접속은 확인하지 못함"),
    }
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
