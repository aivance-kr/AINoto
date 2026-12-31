//! AINoto Desk (이슈 #98). 트레이와 상태 화면만 맡고, 서버 감독은 `desk-supervisor` 가 한다.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod update;

use desk_supervisor::settings::{Change, Paths, View};
use desk_supervisor::{backup, net, Config, Program, State, Status, Supervisor, Timing};
use qrcode::{render::svg, QrCode};
use std::path::PathBuf;
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{include_image, AppHandle, Emitter, Manager, RunEvent, WebviewWindow, WindowEvent};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_opener::OpenerExt;

const STOP_HELPER_ARG: &str = "--send-ctrl-c";
/// 윈도우 로그인 때 자동으로 켜진 경우. 창을 띄우지 않고 트레이에만 있는다
const HIDDEN_ARG: &str = "--hidden";
const TRAY: &str = "main";
const LOG_LINES: usize = 500;

/// 상태에 따라 글자와 활성 여부가 바뀌는 트레이 메뉴 항목
struct TrayItems {
    status: MenuItem<tauri::Wry>,
    start: MenuItem<tauri::Wry>,
    stop: MenuItem<tauri::Wry>,
    open: MenuItem<tauri::Wry>,
}

#[tauri::command]
fn status(supervisor: tauri::State<Supervisor>) -> Status {
    supervisor.status()
}

#[tauri::command]
fn start(supervisor: tauri::State<Supervisor>) {
    supervisor.start();
}

#[tauri::command]
fn stop(supervisor: tauri::State<Supervisor>) {
    supervisor.stop();
}

#[tauri::command]
fn open_board(app: AppHandle) -> Result<(), String> {
    open_page(&app, State::On, "/")
}

#[tauri::command]
fn open_login(app: AppHandle) -> Result<(), String> {
    open_page(&app, State::On, "/admin/login")
}

#[tauri::command]
fn open_setup(app: AppHandle) -> Result<(), String> {
    open_page(&app, State::Installing, "/setup")
}

/// 서버(또는 인스톨러)가 `state` 일 때만 기본 브라우저로 연다.
fn open_page(app: &AppHandle, state: State, path: &str) -> Result<(), String> {
    let status = app.state::<Supervisor>().status();
    let Some(port) = status.port.filter(|_| status.state == state) else {
        return Err("아직 열 수 없습니다. 준비가 끝난 뒤 다시 눌러 주세요.".into());
    };
    app.opener()
        .open_url(format!("http://127.0.0.1:{port}{path}"), None::<&str>)
        .map_err(|e| format!("브라우저를 열지 못했습니다: {e}"))
}

#[tauri::command(async)]
fn read_log(supervisor: tauri::State<Supervisor>) -> Result<String, String> {
    supervisor
        .logs()
        .tail(LOG_LINES)
        .map_err(|e| format!("로그를 읽지 못했습니다: {e}"))
}

/// 설정 화면에 보일 값
#[derive(serde::Serialize)]
struct Settings {
    #[serde(flatten)]
    view: View,
    auto_start: bool,
    /// 접속 주소의 QR(SVG)
    qr: Option<String>,
    pc_url: Option<String>,
    /// 백업에 들어가지 않아 따로 보관해야 하는 파일
    env_file: PathBuf,
}

#[tauri::command(async)]
fn settings(app: AppHandle, supervisor: tauri::State<Supervisor>) -> Result<Settings, String> {
    let view = supervisor.settings()?;
    Ok(Settings {
        env_file: supervisor.data_dir().join(".env"),
        auto_start: app.autolaunch().is_enabled().unwrap_or(false),
        qr: view.url.as_deref().and_then(qr_svg),
        pc_url: net::pc_host()
            .filter(|_| view.url.is_some())
            .map(|host| format!("http://{host}:{}", view.port)),
        view,
    })
}

fn qr_svg(url: &str) -> Option<String> {
    let code = QrCode::new(url).ok()?;
    // 어두운 화면에서도 읽히게 바탕을 항상 희게 둔다
    let mut image = code.render();
    image
        .min_dimensions(180, 180)
        .dark_color(svg::Color("#000"))
        .light_color(svg::Color("#fff"));
    Some(image.build())
}

#[tauri::command(async)]
fn change(supervisor: tauri::State<Supervisor>, change: Change) -> Result<(), String> {
    supervisor.change(change)
}

/// 포트가 사용 중이라 멈췄을 때 제안한 포트로 바꾸고 이어서 켠다(설치 전이면 설치한다).
#[tauri::command(async)]
fn use_port(supervisor: tauri::State<Supervisor>, port: u16) -> Result<(), String> {
    supervisor.change(Change::Port(port))?;
    supervisor.start();
    Ok(())
}

#[tauri::command(async)]
fn set_auto_start(app: AppHandle, on: bool) -> Result<(), String> {
    let auto = app.autolaunch();
    let result = if on { auto.enable() } else { auto.disable() };
    result.map_err(|e| format!("자동 시작을 바꾸지 못했습니다: {e}"))
}

#[tauri::command]
fn open_backups(app: AppHandle) -> Result<(), String> {
    open_page(&app, State::On, "/admin/backups")
}

#[tauri::command(async)]
fn open_backup_dir(app: AppHandle, supervisor: tauri::State<Supervisor>) -> Result<(), String> {
    let dir = backup::dir(supervisor.data_dir());
    // 아직 백업을 만들지 않았으면 폴더가 없다
    std::fs::create_dir_all(&dir).map_err(|e| format!("백업 폴더를 만들지 못했습니다: {e}"))?;
    app.opener()
        .open_path(dir.to_string_lossy(), None::<&str>)
        .map_err(|e| format!("백업 폴더를 열지 못했습니다: {e}"))
}

/// 복사한 위치를 돌려준다. 고르지 않고 닫으면 `None`.
#[tauri::command(async)]
fn copy_backup(
    window: WebviewWindow,
    supervisor: tauri::State<Supervisor>,
) -> Result<Option<PathBuf>, String> {
    let latest = backup::latest(supervisor.data_dir())
        .ok_or("아직 백업이 없습니다. 백업부터 만들어 주세요.")?;
    let name = latest.file_name().unwrap_or_default().to_string_lossy();
    let Some(to) = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("백업을 복사할 위치")
        .set_file_name(name)
        .add_filter("백업 ZIP", &["zip"])
        .blocking_save_file()
    else {
        return Ok(None);
    };
    let to = to.into_path().map_err(|e| e.to_string())?;
    backup::copy(&latest, &to).map_err(|e| format!("백업을 복사하지 못했습니다: {e}"))?;
    Ok(Some(to))
}

/// 고르기와 확인을 마쳐야 서버를 끈다. 어느 쪽이든 취소하면 아무것도 바꾸지 않는다.
#[tauri::command(async)]
fn restore_backup(
    window: WebviewWindow,
    supervisor: tauri::State<Supervisor>,
) -> Result<(), String> {
    let Some(zip) = window
        .dialog()
        .file()
        .set_parent(&window)
        .set_title("되돌릴 백업 선택")
        .set_directory(backup::dir(supervisor.data_dir()))
        .add_filter("백업 ZIP", &["zip"])
        .blocking_pick_file()
    else {
        return Ok(());
    };
    let zip = zip.into_path().map_err(|e| e.to_string())?;
    let name = zip.file_name().unwrap_or_default().to_string_lossy();
    let agreed = window
        .dialog()
        .message(format!(
            "지금 게시판의 글·회원·첨부 파일이 이 백업의 내용으로 모두 바뀝니다. 백업한 뒤에 쓴 글은 사라집니다.\n\n\
             {name}\n\n\
             지금 상태를 남기려면 취소하고 백업부터 만드세요. 복원하는 동안 게시판은 꺼집니다."
        ))
        .title("백업으로 되돌리기")
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "되돌리기".into(),
            "취소".into(),
        ))
        .parent(&window)
        .blocking_show();
    if agreed {
        supervisor.restore(zip)
    } else {
        Ok(())
    }
}

/// 정보 화면에 보일 값
#[derive(serde::Serialize)]
struct About {
    desk: &'static str,
    server: &'static str,
    notice: &'static str,
}

#[tauri::command]
fn about() -> About {
    About {
        desk: env!("CARGO_PKG_VERSION"),
        server: env!("AINOTO_VERSION"),
        notice: include_str!("../licenses/NOTICE.txt"),
    }
}

#[tauri::command]
fn open_licenses(app: AppHandle) -> Result<(), String> {
    let dir = app.path().resource_dir().map_err(|e| e.to_string())?;
    app.opener()
        .open_path(dir.join("licenses").to_string_lossy(), None::<&str>)
        .map_err(|e| format!("라이선스 폴더를 열지 못했습니다: {e}"))
}

/// 화면이 GitHub 에서 읽은 릴리즈 태그 중 지금보다 새 버전을 고른다.
#[tauri::command]
fn newer_release(tags: Vec<String>) -> Option<String> {
    update::newest(env!("CARGO_PKG_VERSION"), &tags)
}

#[tauri::command]
fn open_release(app: AppHandle, version: String) -> Result<(), String> {
    let url = update::page(&version).ok_or("버전을 읽을 수 없습니다.")?;
    app.opener()
        .open_url(url, None::<&str>)
        .map_err(|e| format!("브라우저를 열지 못했습니다: {e}"))
}

fn main() {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some(STOP_HELPER_ARG) {
        let sent = args
            .next()
            .and_then(|pid| pid.parse().ok())
            .is_some_and(|pid| desk_supervisor::send_ctrl_c(pid).is_ok());
        std::process::exit(if sent { 0 } else { 1 });
    }

    tauri::Builder::default()
        // 다른 플러그인보다 먼저 등록해야 두 번째 실행이 바로 끝난다
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            show_window(app)
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .arg(HIDDEN_ARG)
                .build(),
        )
        .invoke_handler(tauri::generate_handler![
            status,
            start,
            stop,
            open_setup,
            open_login,
            open_board,
            read_log,
            settings,
            change,
            use_port,
            set_auto_start,
            open_backups,
            open_backup_dir,
            copy_backup,
            restore_backup,
            about,
            open_licenses,
            newer_release,
            open_release
        ])
        .setup(|app| {
            build_tray(app.handle())?;
            let handle = app.handle().clone();
            let mut opened = None;
            let supervisor = Supervisor::new(config(app.handle())?, move |status| {
                // 기다리지 않고 맡기기만 한다. 끝낼 때는 메인 스레드가 감독을 기다려 서로 멈출 수 있다
                let (app, status) = (handle.clone(), status.clone());
                // 설치 코드가 나왔으면 인스톨러가 요청을 받는 중이다. 설치마다 한 번만 연다
                let open = status.setup_code.is_some() && opened != status.pid;
                if open {
                    opened = status.pid;
                }
                let _ = handle.run_on_main_thread(move || {
                    show_status(&app, &status);
                    if open {
                        // 실패해도 화면의 "설치 화면 열기"로 다시 열 수 있다
                        let _ = open_setup(app);
                    }
                });
            });
            show_status(app.handle(), &supervisor.status());
            // 설치는 저절로 시작하지 않는다
            if supervisor.status().installed && supervisor.settings().is_ok_and(|s| s.auto_serve) {
                supervisor.start();
            }
            app.manage(supervisor);
            if !std::env::args().any(|arg| arg == HIDDEN_ARG) {
                show_window(app.handle());
            }
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .build(tauri::generate_context!())
        .expect("AINoto Desk 를 시작하지 못했습니다")
        .run(|app, event| {
            // 트레이 종료 말고 다른 길로 끝나도 서버를 남기지 않는다
            if let RunEvent::Exit = event {
                if let Some(supervisor) = app.try_state::<Supervisor>() {
                    supervisor.shutdown();
                }
            }
        });
}

/// 개발 중에는 `AINOTO_DESK_BIN_DIR`(서버 실행 파일)과 `AINOTO_DESK_DATA_DIR`(데이터)로 바꾼다.
fn config(app: &AppHandle) -> Result<Config, Box<dyn std::error::Error>> {
    let env_dir = |key| {
        std::env::var_os(key)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let desk = std::env::current_exe()?;
    let bin_dir = match env_dir("AINOTO_DESK_BIN_DIR") {
        // 자식은 데이터 디렉터리에서 실행하므로 상대 경로를 미리 푼다
        Some(dir) => std::path::absolute(dir)?,
        None => desk
            .parent()
            .ok_or("실행 파일 위치를 알 수 없습니다")?
            .into(),
    };
    let data_dir = env_dir("AINOTO_DESK_DATA_DIR")
        .map(std::path::absolute)
        .transpose()?;
    let home = app.path().local_data_dir()?.join("AINoto");
    Ok(Config {
        paths: Paths::new(&home, data_dir),
        server: Program {
            path: bin_dir.join(format!("ainoto{}", std::env::consts::EXE_SUFFIX)),
            args: Vec::new(),
        },
        installer: Program {
            path: bin_dir.join(format!("ainoto-install{}", std::env::consts::EXE_SUFFIX)),
            args: Vec::new(),
        },
        restore: Program {
            path: bin_dir.join(format!("ainoto-restore{}", std::env::consts::EXE_SUFFIX)),
            args: Vec::new(),
        },
        stop_helper: Program {
            path: desk,
            args: vec![STOP_HELPER_ARG.into()],
        },
        timing: Timing::default(),
    })
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let item =
        |id: &str, text: &str, enabled| MenuItem::with_id(app, id, text, enabled, None::<&str>);
    let items = TrayItems {
        status: item("status", "", false)?,
        start: item("start", "켜기", false)?,
        stop: item("stop", "끄기", false)?,
        open: item("open", "게시판 열기", false)?,
    };
    let menu = Menu::with_items(
        app,
        &[
            &items.status,
            &PredefinedMenuItem::separator(app)?,
            &items.open,
            &items.start,
            &items.stop,
            &PredefinedMenuItem::separator(app)?,
            &item("show", "창 보기", true)?,
            &item("quit", "종료", true)?,
        ],
    )?;
    TrayIconBuilder::with_id(TRAY)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "open" => {
                let _ = open_board(app.clone());
            }
            "start" => app.state::<Supervisor>().start(),
            "stop" => app.state::<Supervisor>().stop(),
            "show" => show_window(app),
            "quit" => {
                // 서버가 끝나기를 기다리는 동안 화면이 멈추지 않게 따로 돌린다
                let app = app.clone();
                std::thread::spawn(move || {
                    app.state::<Supervisor>().shutdown();
                    app.exit(0);
                });
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_window(tray.app_handle());
            }
        })
        .build(app)?;
    app.manage(items);
    Ok(())
}

fn show_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// 트레이와 화면에 상태를 반영한다. 일부가 실패해도 서버 감독에는 영향이 없다.
fn show_status(app: &AppHandle, status: &Status) {
    let label = label(status.state);
    let items = app.state::<TrayItems>();
    let _ = items.status.set_text(format!("서버: {label}"));
    let _ = items.start.set_enabled(can_start(status));
    let _ = items.stop.set_enabled(can_stop(status));
    let _ = items.open.set_enabled(status.state == State::On);
    if let Some(tray) = app.tray_by_id(TRAY) {
        let _ = tray.set_icon(Some(icon(status.state)));
        let _ = tray.set_tooltip(Some(format!("AINoto Desk - {label}")));
    }
    let _ = app.emit("status", status);
}

fn can_start(status: &Status) -> bool {
    // 설치는 안내가 있는 창에서 시작한다
    !status.active && status.installed
}

fn can_stop(status: &Status) -> bool {
    status.active && status.installed && !matches!(status.state, State::Stopping | State::Restoring)
}

fn label(state: State) -> &'static str {
    match state {
        State::NotInstalled => "설치 전",
        State::Installing => "설치 중",
        State::Off => "꺼짐",
        State::Starting => "시작 중",
        State::On => "켜짐",
        State::Stopping => "끄는 중",
        State::Restoring => "복원 중",
        State::Error => "오류",
    }
}

fn icon(state: State) -> Image<'static> {
    match state {
        State::NotInstalled | State::Off => include_image!("icons/tray-off.png"),
        State::Installing | State::Starting | State::Stopping | State::Restoring => {
            include_image!("icons/tray-busy.png")
        }
        State::On => include_image!("icons/tray-on.png"),
        State::Error => include_image!("icons/tray-error.png"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_is_an_svg_on_white() {
        let svg = qr_svg("http://192.168.0.12:3000").unwrap();
        assert!(svg.contains("<svg") && svg.contains("#fff"), "{svg}");
        // 화면이 막는 인라인 스타일이 없어야 한다
        assert!(!svg.contains("style="), "{svg}");
    }
}
