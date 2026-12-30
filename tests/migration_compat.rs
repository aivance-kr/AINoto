//! 마이그레이션 호환성 규칙(docs/upgrade.md) 검사. 파일만 읽으므로 DB 가 필요 없다.
//!
//! 직전 버전 바이너리가 새 스키마에서 돌지 못할 수 있는 문장이 있으면 첫 줄에
//! `-- 비호환: 사유` 또는 (확인해 보니 괜찮다면) `-- 호환: 사유` 를 적어야 한다.

use std::{collections::BTreeMap, fs, path::Path};

const DIRS: [&str; 3] = ["migrations", "migrations-postgres", "migrations-sqlite"];
/// 이 버전까지는 규칙이 생기기 전 파일이다. 적용된 파일은 고칠 수 없어 검사하지 않는다.
const BASELINE: i64 = 20261222100000;

/// 직전 바이너리의 조회·저장을 깨뜨릴 수 있는 문장인가.
fn is_risky(sql: &str) -> bool {
    let sql: String = sql
        .lines()
        .map(|l| l.split("--").next().unwrap_or(""))
        .collect::<Vec<_>>()
        .join(" ")
        .to_uppercase();
    sql.split(';').any(|stmt| {
        let s = format!(
            " {} ",
            stmt.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        let has = |w: &str| s.contains(w);
        if has(" DROP TABLE ") || has(" RENAME ") {
            return true;
        }
        if !has(" ALTER TABLE ") {
            return has(" CREATE UNIQUE INDEX ");
        }
        has(" DROP ")
            || has(" MODIFY ")
            || has(" CHANGE ")
            || has(" ALTER COLUMN ")
            || has(" UNIQUE ")
            || has(" CHECK ")
            || has(" CHECK(")
            || (has(" ADD ") && has(" NOT NULL") && !has(" DEFAULT "))
    })
}

/// 첫 줄 표시. `Some(true)` 는 비호환, `Some(false)` 는 확인을 마친 호환.
fn marker(sql: &str) -> Option<bool> {
    let first = sql.lines().next().unwrap_or("");
    let reason = |p: &str| first.strip_prefix(p).is_some_and(|r| !r.trim().is_empty());
    if reason("-- 비호환:") {
        Some(true)
    } else if reason("-- 호환:") {
        Some(false)
    } else {
        None
    }
}

fn up_files(dir: &str) -> BTreeMap<String, String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
    fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter_map(|p| {
            let name = p
                .file_name()?
                .to_str()?
                .strip_suffix(".up.sql")?
                .to_string();
            let down = root.join(format!("{name}.down.sql"));
            assert!(down.exists(), "{dir}/{name}: down.sql 이 없습니다");
            Some((name, fs::read_to_string(&p).unwrap()))
        })
        .collect()
}

#[test]
fn risky_statements_are_detected() {
    for sql in [
        "ALTER TABLE posts DROP COLUMN a;",
        "drop table posts;",
        "ALTER TABLE a RENAME TO b;",
        "ALTER TABLE a\n  MODIFY b INT NOT NULL DEFAULT 0;",
        "ALTER TABLE a ALTER COLUMN b TYPE TEXT;",
        "ALTER TABLE a ADD COLUMN b INT NOT NULL;",
        "CREATE UNIQUE INDEX i ON a (b);",
        "ALTER TABLE a ADD CONSTRAINT c CHECK (b > 0);",
    ] {
        assert!(is_risky(sql), "{sql}");
    }
    for sql in [
        "CREATE TABLE a (id INT NOT NULL, b INT UNIQUE);",
        "ALTER TABLE a ADD COLUMN b INT NULL;",
        "ALTER TABLE a ADD COLUMN b INT NOT NULL DEFAULT 0;",
        "CREATE INDEX i ON a (b);",
        "-- DROP TABLE a\nINSERT INTO a VALUES (1);",
    ] {
        assert!(!is_risky(sql), "{sql}");
    }
}

#[test]
fn marker_needs_a_reason_on_the_first_line() {
    assert_eq!(marker("-- 비호환: 컬럼 삭제\nSELECT 1;"), Some(true));
    assert_eq!(marker("-- 호환: 쓰지 않는 컬럼"), Some(false));
    assert_eq!(marker("-- 비호환:\nSELECT 1;"), None);
    assert_eq!(marker("SELECT 1;\n-- 비호환: 늦음"), None);
}

#[test]
fn new_migrations_declare_compatibility() {
    let all = DIRS.map(up_files);
    let names = |i: usize| all[i].keys().collect::<Vec<_>>();
    assert_eq!(
        names(0),
        names(1),
        "MySQL 과 PostgreSQL 마이그레이션 목록이 다릅니다"
    );
    assert_eq!(
        names(0),
        names(2),
        "MySQL 과 SQLite 마이그레이션 목록이 다릅니다"
    );

    for (dir, files) in DIRS.iter().zip(&all) {
        for (name, sql) in files {
            let version: i64 = name.split('_').next().unwrap().parse().unwrap();
            assert!(
                version <= BASELINE || !is_risky(sql) || marker(sql).is_some(),
                "{dir}/{name}.up.sql: 직전 버전이 새 스키마에서 돌지 못할 수 있습니다. \
                 첫 줄에 `-- 비호환: 사유` 또는 `-- 호환: 사유` 를 적으세요(docs/upgrade.md)"
            );
        }
    }
}
