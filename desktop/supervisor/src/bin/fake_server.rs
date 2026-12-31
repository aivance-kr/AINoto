//! 감독 테스트용 가짜 서버. 배포물에 넣지 않는다.
//! serve | crash | stubborn | install | install-stuck | silent | host <home> | ctrl-c <pid>

use desk_supervisor::{settings::Paths, Config, Program, State, Supervisor, Timing};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args[0].as_str() {
        "serve" => serve(),
        "crash" => {
            eprintln!("설치 코드: deadbeef");
            std::process::exit(3);
        }
        "stubborn" => {
            ignore_stop();
            serve()
        }
        "install" => install(&args[1..], true),
        "install-stuck" => install(&args[1..], false),
        "silent" => std::thread::sleep(Duration::from_secs(60)),
        "host" => host(&args[1]),
        "ctrl-c" => desk_supervisor::send_ctrl_c(args[1].parse().unwrap()).unwrap(),
        other => panic!("모르는 동작: {other}"),
    }
}

fn serve() {
    let host = std::env::var("APP_HOST").unwrap();
    let port = std::env::var("APP_PORT").unwrap();
    println!("cwd={}", std::env::current_dir().unwrap().display());
    println!("listen={host}:{port}");
    let listener = TcpListener::bind(format!("{host}:{port}")).unwrap();
    for stream in listener.incoming() {
        let mut stream = stream.unwrap();
        let _ = stream.read(&mut [0; 1024]);
        // `unready` 파일이 있으면 DB 가 끊긴 서버처럼 503 을 준다
        let status = if std::path::Path::new("unready").exists() {
            "503 Service Unavailable"
        } else {
            "200 OK"
        };
        let _ = write!(stream, "HTTP/1.1 {status}\r\ncontent-length: 0\r\n\r\n");
    }
}

/// 요청을 한 번 받으면 `.env` 를 만든다. `exit` 가 아니면 브라우저가 연결을 붙든 것처럼 계속 떠 있다.
fn install(args: &[String], exit: bool) {
    println!("args={}", args.join(" "));
    let option = |name: &str| {
        let i = args.iter().position(|a| a == name).unwrap();
        args[i + 1].clone()
    };
    let port = option("--port");
    let listener = TcpListener::bind(format!("{}:{port}", option("--host"))).unwrap();
    println!("  설치 코드: feedc0de");
    for stream in listener.incoming() {
        // 연결만 해 보는 확인은 넘긴다
        if stream.unwrap().read(&mut [0; 1024]).unwrap_or(0) == 0 {
            continue;
        }
        std::fs::write(".env", format!("APP_PORT={port}\n")).unwrap();
        if exit {
            return;
        }
    }
}

fn ignore_stop() {
    // SAFETY: 이 프로세스의 신호 처리만 바꾼다
    #[cfg(unix)]
    unsafe {
        libc::signal(libc::SIGTERM, libc::SIG_IGN);
    }
    #[cfg(windows)]
    unsafe {
        windows_sys::Win32::System::Console::SetConsoleCtrlHandler(None, 1);
    }
}

/// Desk 가 비정상 종료한 상황: 서버를 켠 뒤 정리 없이 죽는다.
fn host(home: &str) {
    let me = |arg: &str| Program {
        path: std::env::current_exe().unwrap(),
        args: vec![arg.into()],
    };
    let supervisor = Supervisor::new(
        Config {
            paths: Paths::new(home.as_ref(), None),
            server: me("serve"),
            installer: me("install"),
            stop_helper: me("ctrl-c"),
            timing: Timing {
                poll: Duration::from_millis(50),
                ..Timing::default()
            },
        },
        |_| {},
    );
    supervisor.start();
    while supervisor.status().state != State::On {
        std::thread::sleep(Duration::from_millis(50));
    }
    std::process::abort();
}
