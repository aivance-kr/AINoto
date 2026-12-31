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
        "about",
        "open_licenses",
        "newer_release",
        "open_release",
    ];
    let manifest = tauri_build::AppManifest::new().commands(commands);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("Tauri 빌드 준비 실패");

    println!("cargo:rustc-env=AINOTO_VERSION={}", server_version());
}

/// 함께 넣는 서버의 버전. 같은 커밋에서 빌드하므로 저장소 루트의 값을 쓴다.
fn server_version() -> String {
    let manifest = concat!(env!("CARGO_MANIFEST_DIR"), "/../../Cargo.toml");
    println!("cargo:rerun-if-changed={manifest}");
    std::fs::read_to_string(manifest)
        .expect("서버의 Cargo.toml 을 읽지 못함")
        .lines()
        .skip_while(|line| line.trim() != "[package]")
        .find_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .expect("서버의 Cargo.toml 에 version 이 없음")
        .into()
}
