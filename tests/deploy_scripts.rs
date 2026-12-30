//! 배포·롤백 스크립트 시험을 `cargo test` 에서 함께 돌린다(DB 불필요).
#![cfg(unix)]

use std::process::Command;

#[test]
fn deploy_keeps_previous_binary_and_rollback_restores_it() {
    let out = Command::new("bash")
        .arg("deploy/tests/deploy-rollback-test.sh")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .expect("bash 실행 실패");
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
