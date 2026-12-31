fn main() {
    // 화면이 부를 수 있는 명령을 여기에 적힌 것으로 제한한다
    let commands = &[
        "status",
        "start",
        "stop",
        "open_setup",
        "open_login",
        "open_board",
        "read_log",
        "settings",
        "change",
        "use_port",
        "set_auto_start",
        "open_backups",
        "open_backup_dir",
        "copy_backup",
        "restore_backup",
    ];
    let manifest = tauri_build::AppManifest::new().commands(commands);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("Tauri 빌드 준비 실패");
}
