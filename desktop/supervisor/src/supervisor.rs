//! 서버 감독. 작업 스레드 하나가 자식을 소유하고, 화면은 명령을 보내고 상태를 받는다.

use crate::settings::{self, Paths};
use crate::{health, logs, logs::Logs, policy::RestartPolicy, process::Process};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// `.env` 가 생긴 뒤 인스톨러가 스스로 끝나기를 기다리는 시간. 완료 화면이 나갈 만큼은 준다
const INSTALLER_EXIT: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    NotInstalled,
    Installing,
    Off,
    Starting,
    On,
    Stopping,
    Error,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Status {
    pub state: State,
    /// 서버 프로세스가 있거나 곧 다시 시작한다. 오류 상태여도 끌 수 있는지 판단한다.
    pub active: bool,
    pub message: String,
    pub port: Option<u16>,
    pub pid: Option<u32>,
    pub installed: bool,
    /// 설치 화면에 넣을 코드. 화면에만 보여 주고 로그에는 남기지 않는다
    pub setup_code: Option<String>,
    /// 방금 설치를 마치고 켰다. 운영자 로그인을 안내한다
    pub just_installed: bool,
}

#[derive(Clone)]
pub struct Program {
    pub path: PathBuf,
    pub args: Vec<String>,
}

pub struct Timing {
    /// 상태 확인 간격
    pub poll: Duration,
    /// 정상 종료를 기다리는 시간. 서버의 SHUTDOWN_TIMEOUT_SECS(기본 10초)보다 길어야 한다
    pub stop: Duration,
    /// 응답이 이만큼 없으면 오류로 표시한다. 첫 시작은 마이그레이션 때문에 오래 걸릴 수 있다
    pub unresponsive: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            poll: Duration::from_secs(1),
            stop: Duration::from_secs(20),
            unresponsive: Duration::from_secs(60),
        }
    }
}

pub struct Config {
    pub paths: Paths,
    pub server: Program,
    pub installer: Program,
    /// pid 를 마지막 인자로 받아 `send_ctrl_c` 를 부르는 프로그램(윈도우만 사용)
    pub stop_helper: Program,
    pub timing: Timing,
}

enum Command {
    Start,
    Stop,
    Shutdown,
}

pub struct Supervisor {
    commands: Sender<Command>,
    status: Arc<Mutex<Status>>,
    logs: Logs,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Supervisor {
    /// `on_change` 는 상태가 바뀔 때마다 작업 스레드에서 불린다.
    pub fn new(config: Config, on_change: impl FnMut(&Status) + Send + 'static) -> Self {
        let logs = Logs::new(&config.paths.data_dir);
        let status = Arc::new(Mutex::new(idle_status(&config.paths)));
        let (commands, inbox) = mpsc::channel();
        let worker = Worker {
            config,
            logs: logs.clone(),
            status: status.clone(),
            on_change: Box::new(on_change),
            policy: RestartPolicy::default(),
            phase: Phase::Idle,
            just_installed: false,
        };
        let thread = std::thread::spawn(move || worker.run(inbox));
        Self {
            commands,
            status,
            logs,
            thread: Mutex::new(Some(thread)),
        }
    }

    /// 서버를 켠다. 설치 전이면 설치부터 시작하고, 끝나면 서버를 이어서 켠다.
    pub fn start(&self) {
        let _ = self.commands.send(Command::Start);
    }

    /// 서버를 끈다. 설치 중이면 설치를 취소한다.
    pub fn stop(&self) {
        let _ = self.commands.send(Command::Stop);
    }

    pub fn status(&self) -> Status {
        lock(&self.status).clone()
    }

    pub fn logs(&self) -> &Logs {
        &self.logs
    }

    /// 서버를 끄고 감독을 마친다. 자식이 끝난 뒤에 돌아온다. 여러 번 불러도 된다.
    pub fn shutdown(&self) {
        let _ = self.commands.send(Command::Shutdown);
        // 잠근 채 기다려, 동시에 부른 쪽도 자식이 끝난 뒤에 돌아가게 한다
        let mut thread = lock(&self.thread);
        if let Some(thread) = thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Supervisor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

enum Phase {
    Idle,
    Installing {
        process: Process,
        started: Instant,
        code: Receiver<String>,
        /// `.env` 가 생긴 것을 처음 본 때
        finished: Option<Instant>,
    },
    Running {
        process: Process,
        port: u16,
        started: Instant,
        last_ready: Option<Instant>,
    },
    /// 비정상 종료 뒤 다시 시작하기를 기다린다
    Waiting {
        until: Instant,
    },
}

struct Worker {
    config: Config,
    logs: Logs,
    status: Arc<Mutex<Status>>,
    on_change: Box<dyn FnMut(&Status) + Send>,
    policy: RestartPolicy,
    phase: Phase,
    just_installed: bool,
}

impl Worker {
    fn run(mut self, inbox: Receiver<Command>) {
        loop {
            match inbox.recv_timeout(self.config.timing.poll) {
                Ok(Command::Start) => {
                    if !matches!(self.phase, Phase::Running { .. } | Phase::Installing { .. }) {
                        self.policy.reset();
                        if settings::is_installed(&self.config.paths.data_dir) {
                            self.launch();
                        } else {
                            self.install();
                        }
                    }
                }
                Ok(Command::Stop) => self.halt(),
                Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => {
                    self.halt();
                    return;
                }
                Err(RecvTimeoutError::Timeout) => self.tick(),
            }
        }
    }

    fn install(&mut self) {
        self.phase = Phase::Idle;
        let port = match self.free_port() {
            Ok(port) => port,
            Err(message) => return self.fail(message),
        };
        let data_dir = &self.config.paths.data_dir;
        if let Err(e) = std::fs::create_dir_all(data_dir) {
            return self.fail(format!("데이터 폴더를 만들지 못했습니다: {e}"));
        }
        let mut installer = self.config.installer.clone();
        // 운영자 계정을 만들기 전이므로 이 PC 안에서만 연다
        let port_arg = port.to_string();
        let args = ["--desktop", "--host", "127.0.0.1", "--port", &port_arg];
        installer.args.extend(args.map(String::from));
        let (found, code) = mpsc::channel();
        let on_stdout = move |line: &str| {
            if let Some(code) = logs::setup_code(line) {
                let _ = found.send(code.to_string());
            }
        };
        match Process::spawn(&installer, data_dir, &[], &self.logs, on_stdout) {
            Ok(process) => {
                self.logs
                    .note(&format!("설치 시작 (pid {}, 포트 {port})", process.id()));
                self.publish(Status {
                    port: Some(port),
                    pid: Some(process.id()),
                    ..self.status(State::Installing, true, String::new())
                });
                self.phase = Phase::Installing {
                    process,
                    started: Instant::now(),
                    code,
                    finished: None,
                };
            }
            Err(e) => self.fail(format!("설치 프로그램을 실행하지 못했습니다: {e}")),
        }
    }

    /// 인스톨러가 끝난 뒤. `.env` 가 있으면 설치된 것이다.
    fn install_ended(&mut self) {
        self.phase = Phase::Idle;
        if !settings::is_installed(&self.config.paths.data_dir) {
            return self.fail(
                "설치를 마치기 전에 설치 프로그램이 끝났습니다. 로그를 확인하고 다시 시작해 주세요."
                    .into(),
            );
        }
        self.logs.note("설치 완료");
        self.just_installed = true;
        self.launch();
    }

    fn free_port(&self) -> Result<u16, String> {
        let port = settings::port(&self.config.paths)?;
        if health::port_is_free(port) {
            Ok(port)
        } else {
            Err(format!(
                "다른 프로그램이 {port} 포트를 쓰고 있어 시작하지 못했습니다."
            ))
        }
    }

    fn launch(&mut self) {
        self.phase = Phase::Idle;
        let paths = &self.config.paths;
        if !settings::is_installed(&paths.data_dir) {
            self.publish(idle_status(paths));
            return;
        }
        let port = match self.free_port() {
            Ok(port) => port,
            Err(message) => return self.fail(message),
        };
        let env = [
            ("APP_HOST", "127.0.0.1".to_string()),
            ("APP_PORT", port.to_string()),
        ];
        match Process::spawn(
            &self.config.server,
            &paths.data_dir,
            &env,
            &self.logs,
            |_| {},
        ) {
            Ok(process) => {
                self.logs
                    .note(&format!("서버 시작 (pid {}, 포트 {port})", process.id()));
                self.publish(Status {
                    port: Some(port),
                    pid: Some(process.id()),
                    ..self.status(State::Starting, true, String::new())
                });
                self.phase = Phase::Running {
                    process,
                    port,
                    started: Instant::now(),
                    last_ready: None,
                };
            }
            Err(e) => self.fail(format!("서버를 실행하지 못했습니다: {e}")),
        }
    }

    fn tick(&mut self) {
        match &mut self.phase {
            // 설치 여부는 Desk 밖에서 바뀔 수 있다. 오류 안내는 다시 켤 때까지 남긴다
            Phase::Idle => {
                if lock(&self.status).state != State::Error {
                    self.publish(idle_status(&self.config.paths));
                }
            }
            Phase::Installing {
                process,
                started,
                code,
                finished,
            } => {
                // 끝났거나 상태를 알 수 없으면 `.env` 로 판단한다
                if !matches!(process.exited(), Ok(None)) {
                    return self.install_ended();
                }
                if settings::is_installed(&self.config.paths.data_dir) {
                    // 브라우저가 연결을 붙들고 있으면 인스톨러가 끝나지 않을 수 있다
                    if finished.get_or_insert_with(Instant::now).elapsed() >= INSTALLER_EXIT {
                        self.stop_process();
                        self.install_ended();
                    }
                    return;
                }
                let mut next = lock(&self.status).clone();
                if let Ok(code) = code.try_recv() {
                    next.state = State::Installing;
                    next.message.clear();
                    next.setup_code = Some(code);
                } else if next.setup_code.is_none()
                    && started.elapsed() >= self.config.timing.unresponsive
                {
                    next.state = State::Error;
                    next.message =
                        "설치 프로그램이 응답하지 않습니다. 취소하고 다시 시작해 주세요.".into();
                }
                self.publish(next);
            }
            Phase::Waiting { until } => {
                if Instant::now() >= *until {
                    self.launch();
                }
            }
            Phase::Running {
                process,
                port,
                started,
                last_ready,
            } => match process.exited() {
                Ok(None) => {
                    let ready = health::ready(*port);
                    if ready {
                        *last_ready = Some(Instant::now());
                    }
                    let silent = last_ready.unwrap_or(*started).elapsed();
                    let mut next = lock(&self.status).clone();
                    if ready {
                        next.state = State::On;
                        next.message.clear();
                    } else if silent >= self.config.timing.unresponsive {
                        next.state = State::Error;
                        next.message =
                            "서버가 응답하지 않습니다. 로그를 확인하거나 껐다가 다시 켜 주세요."
                                .into();
                    }
                    self.publish(next);
                }
                Ok(Some(status)) => {
                    let uptime = started.elapsed();
                    self.crashed(&status.to_string(), uptime);
                }
                Err(e) => {
                    let uptime = started.elapsed();
                    self.crashed(&e.to_string(), uptime);
                }
            },
        }
    }

    fn crashed(&mut self, reason: &str, uptime: Duration) {
        self.logs
            .note(&format!("서버가 예기치 않게 끝남 ({reason})"));
        self.phase = Phase::Idle;
        let Some(delay) = self.policy.next_delay(uptime) else {
            return self.fail(
                "서버가 시작하자마자 끝나기를 반복해 멈췄습니다. 로그를 확인해 주세요.".into(),
            );
        };
        self.phase = Phase::Waiting {
            until: Instant::now() + delay,
        };
        let message = format!(
            "서버가 예기치 않게 끝나 {}초 뒤 다시 시작합니다.",
            delay.as_secs()
        );
        self.publish(self.status(State::Starting, true, message));
    }

    fn halt(&mut self) {
        if matches!(self.phase, Phase::Running { .. } | Phase::Installing { .. }) {
            let mut stopping = lock(&self.status).clone();
            stopping.state = State::Stopping;
            stopping.message.clear();
            stopping.setup_code = None;
            self.publish(stopping);
        }
        self.stop_process();
        self.just_installed = false;
        self.publish(idle_status(&self.config.paths));
    }

    /// 자식이 있으면 끝내고 기다린다.
    fn stop_process(&mut self) {
        let (process, name) = match std::mem::replace(&mut self.phase, Phase::Idle) {
            Phase::Running { process, .. } => (process, "서버"),
            Phase::Installing { process, .. } => (process, "설치 프로그램"),
            Phase::Idle | Phase::Waiting { .. } => return,
        };
        match process.stop(self.config.timing.stop, &self.config.stop_helper) {
            Ok(true) => self.logs.note(&format!("{name} 정상 종료")),
            Ok(false) => self
                .logs
                .note(&format!("정상 종료 신호가 듣지 않아 {name} 강제 종료함")),
            Err(e) => self.logs.note(&format!("{name} 종료 확인 실패: {e}")),
        }
    }

    fn fail(&mut self, message: String) {
        self.logs.note(&message);
        self.publish(self.status(State::Error, false, message));
    }

    fn status(&self, state: State, active: bool, message: String) -> Status {
        Status {
            state,
            active,
            message,
            just_installed: self.just_installed,
            ..idle_status(&self.config.paths)
        }
    }

    fn publish(&mut self, next: Status) {
        let mut current = lock(&self.status);
        if *current != next {
            *current = next.clone();
            // 콜백이 status() 를 불러도 멈추지 않게 먼저 푼다
            drop(current);
            (self.on_change)(&next);
        }
    }
}

fn idle_status(paths: &Paths) -> Status {
    let installed = settings::is_installed(&paths.data_dir);
    Status {
        state: if installed {
            State::Off
        } else {
            State::NotInstalled
        },
        active: false,
        message: String::new(),
        port: None,
        pid: None,
        installed,
        setup_code: None,
        just_installed: false,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}
