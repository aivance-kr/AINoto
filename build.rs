fn main() {
    // 마이그레이션 파일이 추가/변경되면 sqlx::migrate! 내장분을 다시 빌드한다.
    println!("cargo:rerun-if-changed=migrations");
    println!("cargo:rerun-if-changed=migrations-postgres");
    println!("cargo:rerun-if-changed=migrations-sqlite");
}
