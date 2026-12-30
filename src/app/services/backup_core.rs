//! 백업 ZIP 의 생성·복원 핵심 (이슈 #150). HTTP·잡·`crate::` 모듈에 의존하지 않는다.
//! 앱(`services/backup.rs`)과 복원 바이너리(`src/bin/ainoto-restore.rs`)가 `#[path]` 로 함께 쓴다.
//!
//! ZIP 구조
//! - `manifest.json`: 형식 버전·DB 종류·마이그레이션 버전·표별 컬럼/행 수·파일 수
//! - `db/<표>.jsonl`: 한 줄이 한 행. 모든 값을 문자열(또는 null)로 캐스팅해 담아 DB 종류별 타입 처리를 피한다
//! - `files/<경로>`: [`BACKUP_DIRS`] 아래 파일. **`.env` 등 그 밖의 파일은 절대 넣지 않는다**
//!
//! 복원은 같은 DB 종류끼리만 한다(MySQL 덤프 → MySQL, PostgreSQL → PostgreSQL).
#![allow(dead_code)]

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use sqlx::{Connection, Row};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};

#[cfg(feature = "mysql")]
pub type Db = sqlx::MySql;
#[cfg(feature = "postgres")]
pub type Db = sqlx::Postgres;
#[cfg(feature = "sqlite")]
pub type Db = sqlx::Sqlite;
pub type Pool = sqlx::Pool<Db>;
type Conn = <Db as sqlx::Database>::Connection;
pub type R<T> = Result<T, String>;

#[cfg(feature = "mysql")]
const DB_KIND: &str = "mysql";
#[cfg(feature = "postgres")]
const DB_KIND: &str = "postgres";
#[cfg(feature = "sqlite")]
const DB_KIND: &str = "sqlite";

pub const FORMAT: u32 = 1;
/// 백업·복원 대상 디렉터리(앱 실행 디렉터리 기준). `storage/backups` 는 넣지 않는다(백업이 백업을 품지 않게).
pub const BACKUP_DIRS: &[&str] = &[
    "storage/images",
    "storage/attachments",
    "storage/plugins",
    "storage/themes",
    "public/uploads",
];
/// 백업하지 않는 표: 세션·큐·크론 락은 일시 상태이고, `backups` 는 파일 목록이라 복원하면 어긋난다.
const EXCLUDED_TABLES: &[&str] = &["sessions", "queue_jobs", "cron_locks", "backups"];
const BATCH: usize = 2000;
/// 구문 하나에 묶을 수 있는 값의 수. SQLite 의 상한은 32766 이다.
#[cfg(not(feature = "sqlite"))]
const MAX_BINDS: usize = 60000;
#[cfg(feature = "sqlite")]
const MAX_BINDS: usize = 32000;

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Column {
    pub name: String,
    /// MySQL `data_type` / PostgreSQL `udt_name` / SQLite 선언 타입
    pub ty: String,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct TableInfo {
    pub name: String,
    pub columns: Vec<Column>,
    pub rows: u64,
}

#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct Manifest {
    pub format: u32,
    pub db_kind: String,
    pub created_at: String,
    pub migration_version: i64,
    /// 외래 키 순서(부모 먼저). 복원은 이 순서로 넣고 거꾸로 지운다.
    pub tables: Vec<TableInfo>,
    pub files: u64,
}

fn e<E: std::fmt::Display>(err: E) -> String {
    err.to_string()
}

fn safe_ident(s: &str) -> R<&str> {
    if !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        Ok(s)
    } else {
        Err(format!("지원하지 않는 식별자: {s}"))
    }
}

#[cfg(not(feature = "postgres"))]
fn q(name: &str) -> String {
    format!("`{name}`")
}
#[cfg(feature = "postgres")]
fn q(name: &str) -> String {
    format!("\"{name}\"")
}

/// 값을 문자열로 읽는 SELECT 식
#[cfg(feature = "mysql")]
fn text_expr(col: &str) -> String {
    format!("CAST({} AS CHAR)", q(col))
}
#[cfg(feature = "postgres")]
fn text_expr(col: &str) -> String {
    format!("{}::text", q(col))
}
#[cfg(feature = "sqlite")]
fn text_expr(col: &str) -> String {
    format!("CAST({} AS TEXT)", q(col))
}

#[cfg(feature = "mysql")]
fn is_binary(ty: &str) -> bool {
    matches!(
        ty.to_ascii_lowercase().as_str(),
        "blob"
            | "tinyblob"
            | "mediumblob"
            | "longblob"
            | "binary"
            | "varbinary"
            | "bit"
            | "geometry"
    )
}
#[cfg(feature = "postgres")]
fn is_binary(ty: &str) -> bool {
    matches!(ty, "bytea" | "bit" | "varbit")
}
#[cfg(feature = "sqlite")]
fn is_binary(ty: &str) -> bool {
    // 타입 없이 선언한 컬럼도 BLOB 으로 취급된다
    ty.is_empty() || ty.to_ascii_uppercase().contains("BLOB")
}

// ───────────────────────── 스키마 조회 ─────────────────────────

#[cfg(feature = "mysql")]
const SQL_TABLES: &str = "SELECT CAST(table_name AS CHAR) FROM information_schema.tables \
    WHERE table_schema = DATABASE() AND table_type = 'BASE TABLE' ORDER BY 1";
#[cfg(feature = "postgres")]
const SQL_TABLES: &str = "SELECT table_name::text FROM information_schema.tables \
    WHERE table_schema = current_schema() AND table_type = 'BASE TABLE' ORDER BY 1";
#[cfg(feature = "sqlite")]
const SQL_TABLES: &str = "SELECT name FROM sqlite_master \
    WHERE type = 'table' AND name NOT LIKE 'sqlite!_%' ESCAPE '!' ORDER BY 1";

#[cfg(feature = "mysql")]
const SQL_COLUMNS: &str = "SELECT CAST(column_name AS CHAR), CAST(data_type AS CHAR) \
    FROM information_schema.columns WHERE table_schema = DATABASE() AND table_name = ? \
    ORDER BY ordinal_position";
#[cfg(feature = "postgres")]
const SQL_COLUMNS: &str = "SELECT column_name::text, udt_name::text \
    FROM information_schema.columns WHERE table_schema = current_schema() AND table_name = $1 \
    ORDER BY ordinal_position";
#[cfg(feature = "sqlite")]
const SQL_COLUMNS: &str = "SELECT name, type FROM pragma_table_info(?) ORDER BY cid";

#[cfg(feature = "mysql")]
const SQL_FKS: &str =
    "SELECT DISTINCT CAST(table_name AS CHAR), CAST(referenced_table_name AS CHAR) \
    FROM information_schema.key_column_usage \
    WHERE table_schema = DATABASE() AND referenced_table_name IS NOT NULL";
#[cfg(feature = "postgres")]
const SQL_FKS: &str = "SELECT DISTINCT cl.relname::text, rf.relname::text FROM pg_constraint c \
    JOIN pg_class cl ON cl.oid = c.conrelid JOIN pg_class rf ON rf.oid = c.confrelid \
    JOIN pg_namespace n ON n.oid = cl.relnamespace \
    WHERE c.contype = 'f' AND n.nspname = current_schema()";
#[cfg(feature = "sqlite")]
const SQL_FKS: &str = "SELECT DISTINCT m.name, f.\"table\" FROM sqlite_master m \
    JOIN pragma_foreign_key_list(m.name) f WHERE m.type = 'table'";

/// 백업 대상 표와 컬럼을 외래 키 순서(부모 먼저)로 돌려준다.
async fn schema(conn: &mut Conn) -> R<Vec<TableInfo>> {
    let names: Vec<String> = sqlx::query_scalar(SQL_TABLES)
        .fetch_all(&mut *conn)
        .await
        .map_err(e)?;
    let names: Vec<String> = names
        .into_iter()
        .filter(|n| !n.starts_with('_') && !EXCLUDED_TABLES.contains(&n.as_str()))
        .collect();
    let mut tables = BTreeMap::new();
    for name in &names {
        safe_ident(name)?;
        let rows = sqlx::query(SQL_COLUMNS)
            .bind(name)
            .fetch_all(&mut *conn)
            .await
            .map_err(e)?;
        let mut columns = Vec::new();
        for r in rows {
            let col = Column {
                name: r.try_get::<String, _>(0).map_err(e)?,
                ty: r.try_get::<String, _>(1).map_err(e)?,
            };
            safe_ident(&col.name)?;
            if is_binary(&col.ty) {
                return Err(format!(
                    "{name}.{} 은(는) 바이너리 컬럼({})이라 백업을 지원하지 않습니다.",
                    col.name, col.ty
                ));
            }
            columns.push(col);
        }
        tables.insert(
            name.clone(),
            TableInfo {
                name: name.clone(),
                columns,
                rows: 0,
            },
        );
    }
    // 외래 키 위상 정렬(Kahn). 자기 참조는 무시한다. 순환이 있으면 남은 표를 이름순으로 붙인다.
    let fks: Vec<(String, String)> = sqlx::query_as(SQL_FKS)
        .fetch_all(&mut *conn)
        .await
        .map_err(e)?;
    let mut deps: BTreeMap<String, BTreeSet<String>> =
        names.iter().map(|n| (n.clone(), BTreeSet::new())).collect();
    for (child, parent) in fks {
        if child != parent && deps.contains_key(&child) && deps.contains_key(&parent) {
            deps.get_mut(&child).map(|s| s.insert(parent));
        }
    }
    let mut order = Vec::new();
    while !deps.is_empty() {
        let ready: Vec<String> = deps
            .iter()
            .filter(|(_, d)| d.is_empty())
            .map(|(n, _)| n.clone())
            .collect();
        let ready = if ready.is_empty() {
            deps.keys().cloned().collect()
        } else {
            ready
        };
        for n in &ready {
            deps.remove(n);
        }
        for d in deps.values_mut() {
            for n in &ready {
                d.remove(n);
            }
        }
        order.extend(ready);
    }
    Ok(order
        .into_iter()
        .filter_map(|n| tables.remove(&n))
        .collect())
}

async fn migration_version(conn: &mut Conn) -> R<i64> {
    let v: Option<i64> = sqlx::query_scalar("SELECT MAX(version) FROM _sqlx_migrations")
        .fetch_one(&mut *conn)
        .await
        .map_err(e)?;
    Ok(v.unwrap_or(0))
}

/// 풀에서 연결을 떼어 세션 시간대를 UTC 로 고정한다(풀을 오염시키지 않도록 분리해 쓴다).
/// SQLite 에는 세션 시간대가 없고 시각은 늘 UTC 문자열이다.
async fn utc_conn(pool: &Pool) -> R<Conn> {
    #[cfg_attr(feature = "sqlite", allow(unused_mut))]
    let mut conn = pool.acquire().await.map_err(e)?.detach();
    #[cfg(feature = "mysql")]
    let sql = "SET time_zone = '+00:00'";
    #[cfg(feature = "postgres")]
    let sql = "SET TIME ZONE 'UTC'";
    #[cfg(not(feature = "sqlite"))]
    sqlx::query(sql).execute(&mut conn).await.map_err(e)?;
    Ok(conn)
}

// ───────────────────────── 백업 생성 ─────────────────────────

/// 비밀번호 해시가 들어가므로 소유자만 읽을 수 있게 만든다. 이미 있는 파일은 덮어쓰지 않는다.
fn create_private(path: &Path) -> R<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, 0o600);
    opts.open(path).map_err(e)
}

/// `out` 에 백업 ZIP 을 만든다. `root` 는 [`BACKUP_DIRS`] 의 기준 디렉터리.
pub async fn create_backup(pool: &Pool, out: &Path, root: &Path) -> R<Manifest> {
    let mut zip = zip::ZipWriter::new(create_private(out)?);
    let opts = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(true);

    let mut conn = utc_conn(pool).await?;
    // 읽는 동안 일관된 스냅샷을 쓴다(MySQL 은 기본 REPEATABLE READ). 끝나면 롤백(읽기 전용)
    let mut tx = conn.begin().await.map_err(e)?;
    #[cfg(feature = "postgres")]
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ")
        .execute(&mut *tx)
        .await
        .map_err(e)?;
    let result = dump_db(&mut tx, &mut zip, opts).await;
    tx.rollback().await.ok();
    let (mut tables, version) = result?;

    // 표 목록을 확정한 뒤 파일을 담는다(블로킹 I/O 는 별도 스레드에서)
    let root = root.to_path_buf();
    let (zip, files) = tokio::task::spawn_blocking(move || {
        let n = pack_dirs(&mut zip, opts, &root)?;
        Ok::<_, String>((zip, n))
    })
    .await
    .map_err(e)??;

    let manifest = Manifest {
        format: FORMAT,
        db_kind: DB_KIND.into(),
        created_at: chrono::Utc::now().to_rfc3339(),
        migration_version: version,
        tables: std::mem::take(&mut tables),
        files,
    };
    let mut zip = zip;
    zip.start_file("manifest.json", opts).map_err(e)?;
    serde_json::to_writer_pretty(&mut zip, &manifest).map_err(e)?;
    zip.finish().map_err(e)?;
    Ok(manifest)
}

async fn dump_db(
    conn: &mut Conn,
    zip: &mut zip::ZipWriter<std::fs::File>,
    opts: zip::write::SimpleFileOptions,
) -> R<(Vec<TableInfo>, i64)> {
    let version = migration_version(conn).await?;
    let mut tables = schema(conn).await?;
    for t in &mut tables {
        zip.start_file(format!("db/{}.jsonl", t.name), opts)
            .map_err(e)?;
        let cols: Vec<String> = t.columns.iter().map(|c| text_expr(&c.name)).collect();
        let order: Vec<String> = (1..=t.columns.len()).map(|i| i.to_string()).collect();
        let mut offset = 0usize;
        loop {
            let sql = format!(
                "SELECT {} FROM {} ORDER BY {} LIMIT {BATCH} OFFSET {offset}",
                cols.join(", "),
                q(&t.name),
                order.join(", ")
            );
            let rows = sqlx::query(sqlx::AssertSqlSafe(sql.as_str()))
                .fetch_all(&mut *conn)
                .await
                .map_err(e)?;
            for row in &rows {
                let cells: Vec<Option<String>> = (0..t.columns.len())
                    .map(|i| row.try_get::<Option<String>, _>(i).map_err(e))
                    .collect::<R<_>>()?;
                serde_json::to_writer(&mut *zip, &cells).map_err(e)?;
                zip.write_all(b"\n").map_err(e)?;
            }
            t.rows += rows.len() as u64;
            if rows.len() < BATCH {
                break;
            }
            offset += BATCH;
        }
    }
    Ok((tables, version))
}

fn pack_dirs(
    zip: &mut zip::ZipWriter<std::fs::File>,
    opts: zip::write::SimpleFileOptions,
    root: &Path,
) -> R<u64> {
    let mut n = 0;
    for dir in BACKUP_DIRS {
        n += pack_dir(zip, opts, &root.join(dir), dir)?;
    }
    Ok(n)
}

/// 심볼릭 링크는 따라가지 않고 건너뛴다(밖의 파일이 백업에 새는 것을 막는다).
fn pack_dir(
    zip: &mut zip::ZipWriter<std::fs::File>,
    opts: zip::write::SimpleFileOptions,
    path: &Path,
    name: &str,
) -> R<u64> {
    let Ok(rd) = std::fs::read_dir(path) else {
        return Ok(0); // 디렉터리가 아직 없으면 비어 있는 것으로 본다
    };
    let mut n = 0;
    let mut entries: Vec<_> = rd.filter_map(Result::ok).collect();
    entries.sort_by_key(|d| d.file_name());
    for ent in entries {
        let ft = ent.file_type().map_err(e)?;
        let Some(fname) = ent.file_name().to_str().map(String::from) else {
            continue;
        };
        let child = format!("{name}/{fname}");
        if ft.is_symlink() {
            continue;
        } else if ft.is_dir() {
            n += pack_dir(zip, opts, &ent.path(), &child)?;
        } else if ft.is_file() {
            zip.start_file(format!("files/{child}"), opts).map_err(e)?;
            let mut f = std::fs::File::open(ent.path()).map_err(e)?;
            std::io::copy(&mut f, zip).map_err(e)?;
            n += 1;
        }
    }
    Ok(n)
}

// ───────────────────────── 복원 ─────────────────────────

#[derive(Debug)]
pub struct RestoreReport {
    pub tables: usize,
    pub rows: u64,
    pub files: u64,
    /// 교체 전 기존 디렉터리를 옮겨 둔 곳(확인 뒤 직접 지운다)
    pub old_dir: PathBuf,
}

fn read_manifest(zip_path: &Path) -> R<Manifest> {
    let mut ar = zip::ZipArchive::new(std::fs::File::open(zip_path).map_err(e)?).map_err(e)?;
    let f = ar
        .by_name("manifest.json")
        .map_err(|_| "manifest.json 이 없는 백업 파일입니다.".to_string())?;
    serde_json::from_reader(f).map_err(e)
}

/// 백업 ZIP 을 읽어 manifest 만 돌려준다(검증용).
pub fn inspect(zip_path: &Path) -> R<Manifest> {
    read_manifest(zip_path)
}

/// `files/<경로>` 가 허용된 디렉터리 안인지 확인한다. `..`·절대경로·빈 구간은 거부한다.
/// 윈도우에서는 `\` 도 구분자이고 `:` 는 드라이브·대체 스트림을 뜻하므로 함께 거부한다.
fn allowed_file(rel: &str) -> bool {
    !rel.starts_with('/')
        && !(cfg!(windows) && rel.contains(['\\', ':']))
        && rel
            .split('/')
            .all(|s| !s.is_empty() && s != ".." && s != ".")
        && BACKUP_DIRS
            .iter()
            .any(|d| rel.starts_with(&format!("{d}/")))
}

/// 백업을 현재 DB·파일에 되돌린다. **서버를 멈춘 상태에서** 실행한다.
/// `latest_migration` 은 이 바이너리가 가진 가장 최신 마이그레이션 버전(호출 전에 `run` 을 마쳐 둔다).
pub async fn restore_backup(
    pool: &Pool,
    zip_path: &Path,
    root: &Path,
    latest_migration: i64,
) -> R<RestoreReport> {
    let manifest = read_manifest(zip_path)?;
    if manifest.format != FORMAT {
        return Err(format!("지원하지 않는 백업 형식: {}", manifest.format));
    }
    if manifest.db_kind != DB_KIND {
        return Err(format!(
            "DB 종류가 다릅니다(백업 {}, 현재 {DB_KIND}).",
            manifest.db_kind
        ));
    }
    if manifest.migration_version > latest_migration {
        return Err(format!(
            "백업의 마이그레이션 버전({})이 이 바이너리({latest_migration})보다 새롭습니다. 더 새 버전으로 복원하세요.",
            manifest.migration_version
        ));
    }

    // 1) 현재 DB 와 표·컬럼이 맞는지 확인(DB 를 건드리기 전에)
    let mut conn = utc_conn(pool).await?;
    let live = schema(&mut conn).await?;
    let live_cols: BTreeMap<_, BTreeSet<_>> = live
        .iter()
        .map(|t| {
            (
                t.name.clone(),
                t.columns.iter().map(|c| c.name.clone()).collect(),
            )
        })
        .collect();
    for t in &manifest.tables {
        safe_ident(&t.name)?;
        let Some(have) = live_cols.get(&t.name) else {
            return Err(format!("현재 DB 에 {} 표가 없습니다.", t.name));
        };
        for c in &t.columns {
            safe_ident(&c.name)?;
            if !have.contains(&c.name) {
                return Err(format!(
                    "현재 DB 의 {} 에 {} 컬럼이 없습니다.",
                    t.name, c.name
                ));
            }
        }
    }

    // 2) 압축을 풀어 둔다(DB 전에 ZIP 이 온전한지 확인). 항목 이름은 allowlist 로만 받는다.
    let stage = root.join("storage").join(format!(
        "restore-{}",
        chrono::Utc::now().format("%Y%m%d-%H%M%S")
    ));
    let new_dir = stage.join("new");
    let zp = zip_path.to_path_buf();
    let (nd, st) = (new_dir.clone(), stage.clone());
    let files = tokio::task::spawn_blocking(move || extract(&zp, &nd, &st))
        .await
        .map_err(e)??;

    // 3) DB 교체: 한 트랜잭션에서 자식부터 지우고 부모부터 넣는다. 실패하면 모두 롤백된다.
    let mut tx = conn.begin().await.map_err(e)?;
    for t in manifest.tables.iter().rev() {
        // 표 이름은 위에서 safe_ident 검증 + 현재 DB 표 목록 대조를 통과한 값만 온다.
        sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {}", q(&t.name))))
            .execute(&mut *tx)
            .await
            .map_err(e)?;
    }
    let mut rows = 0u64;
    for t in &manifest.tables {
        let n = load_table(
            &mut tx,
            t,
            &stage.join("db").join(format!("{}.jsonl", t.name)),
        )
        .await?;
        if n != t.rows {
            return Err(format!(
                "{}: 행 수 불일치(백업 {}, 읽음 {n}). 복원을 취소했습니다.",
                t.name, t.rows
            ));
        }
        rows += n;
    }
    #[cfg(feature = "postgres")]
    for t in &manifest.tables {
        if t.columns.iter().any(|c| c.name == "id") {
            let tn = q(&t.name);
            let sql = format!(
                "SELECT setval(pg_get_serial_sequence('{tn}', 'id'), \
                 (SELECT COALESCE(MAX(id), 1) FROM {tn}), (SELECT MAX(id) IS NOT NULL FROM {tn}))"
            );
            // 표 이름은 safe_ident 검증을 통과한 값(q 로 인용)만 들어간다.
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .execute(&mut *tx)
                .await
                .map_err(e)?;
        }
    }
    tx.commit().await.map_err(e)?;

    // 4) 파일 교체: 기존 디렉터리는 지우지 않고 옮겨 둔다
    let old_dir = stage.join("old");
    let root = root.to_path_buf();
    let (nd, od) = (new_dir, old_dir.clone());
    tokio::task::spawn_blocking(move || swap_dirs(&root, &nd, &od))
        .await
        .map_err(e)??;
    Ok(RestoreReport {
        tables: manifest.tables.len(),
        rows,
        files,
        old_dir,
    })
}

/// `db/*.jsonl` 은 `<stage>/db/`, `files/` 는 `<new_dir>/` 로 푼다.
fn extract(zip_path: &Path, new_dir: &Path, stage: &Path) -> R<u64> {
    let mut ar = zip::ZipArchive::new(std::fs::File::open(zip_path).map_err(e)?).map_err(e)?;
    let mut files = 0;
    for i in 0..ar.len() {
        let mut ent = ar.by_index(i).map_err(e)?;
        if ent.is_dir() {
            continue;
        }
        let name = ent.name().map_err(e)?.to_string();
        let dest = if let Some(rel) = name.strip_prefix("files/") {
            if !allowed_file(rel) {
                return Err(format!("허용되지 않는 파일 경로: {name}"));
            }
            files += 1;
            new_dir.join(rel)
        } else if let Some(t) = name
            .strip_prefix("db/")
            .and_then(|n| n.strip_suffix(".jsonl"))
        {
            safe_ident(t)?;
            stage.join("db").join(format!("{t}.jsonl"))
        } else {
            continue;
        };
        std::fs::create_dir_all(dest.parent().unwrap_or(stage)).map_err(e)?;
        let mut out = std::fs::File::create(&dest).map_err(e)?;
        std::io::copy(&mut ent, &mut out).map_err(e)?;
    }
    Ok(files)
}

async fn load_table(conn: &mut Conn, t: &TableInfo, path: &Path) -> R<u64> {
    if t.rows == 0 && !path.exists() {
        return Ok(0);
    }
    let f = std::fs::File::open(path).map_err(|_| format!("{} 덤프가 ZIP 에 없습니다.", t.name))?;
    let mut lines = std::io::BufReader::new(f).lines();
    let ncols = t.columns.len();
    let per = (BATCH / 4).min(MAX_BINDS / ncols.max(1)).max(1);
    let cols = t
        .columns
        .iter()
        .map(|c| q(&c.name))
        .collect::<Vec<_>>()
        .join(", ");
    let mut total = 0u64;
    loop {
        let mut batch: Vec<Vec<Option<String>>> = Vec::with_capacity(per);
        while batch.len() < per {
            let Some(line) = lines.next() else { break };
            let row: Vec<Option<String>> = serde_json::from_str(&line.map_err(e)?).map_err(e)?;
            if row.len() != ncols {
                return Err(format!("{}: 컬럼 수가 맞지 않는 행이 있습니다.", t.name));
            }
            batch.push(row);
        }
        if batch.is_empty() {
            break;
        }
        let mut sql = format!("INSERT INTO {} ({cols}) VALUES ", q(&t.name));
        #[cfg(feature = "postgres")]
        let mut n = 0;
        for (ri, _) in batch.iter().enumerate() {
            if ri > 0 {
                sql.push(',');
            }
            sql.push('(');
            for (ci, c) in t.columns.iter().enumerate() {
                if ci > 0 {
                    sql.push(',');
                }
                #[cfg(feature = "postgres")]
                {
                    n += 1;
                }
                #[cfg(not(feature = "postgres"))]
                {
                    let _ = c;
                    sql.push('?');
                }
                #[cfg(feature = "postgres")]
                sql.push_str(&format!("${n}::{}", safe_ident(&c.ty)?));
            }
            sql.push(')');
        }
        // 표·컬럼 이름은 safe_ident 검증을 통과한 값, 행 값은 모두 바인딩한다.
        let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.as_str()));
        for row in &batch {
            for cell in row {
                query = query.bind(cell.clone());
            }
        }
        query.execute(&mut *conn).await.map_err(e)?;
        total += batch.len() as u64;
    }
    Ok(total)
}

/// 기존 `BACKUP_DIRS` 를 `old` 로 옮기고 새 디렉터리를 제자리에 둔다.
fn swap_dirs(root: &Path, new_dir: &Path, old_dir: &Path) -> R<()> {
    for dir in BACKUP_DIRS {
        let live = root.join(dir);
        if live.exists() {
            let dest = old_dir.join(dir);
            std::fs::create_dir_all(dest.parent().unwrap_or(old_dir)).map_err(e)?;
            std::fs::rename(&live, &dest).map_err(|err| {
                format!(
                    "{dir} 이동 실패({err}). DB 는 이미 복원됐습니다. {} 를 수동으로 옮기세요.",
                    new_dir.display()
                )
            })?;
        }
        let staged = new_dir.join(dir);
        if staged.exists() {
            std::fs::create_dir_all(live.parent().unwrap_or(root)).map_err(e)?;
            std::fs::rename(&staged, &live).map_err(|err| {
                format!(
                    "{dir} 배치 실패({err}). {} 에서 수동으로 옮기세요.",
                    staged.display()
                )
            })?;
        }
    }
    Ok(())
}

// ───────────────────────── 대조 ─────────────────────────

type Digest = [u8; 32];

/// 백업과 현재 DB·파일을 대조해 다른 점을 돌려준다(비어 있으면 일치). DB 와 업로드 파일은 읽기만 한다.
///
/// 현재 상태를 백업과 같은 방법으로 `storage/verify-*.zip` 에 떠서 비교하고 지운다.
/// 임시 덤프에도 비밀번호 해시가 들어가므로 공용 임시 폴더는 쓰지 않는다.
pub async fn verify_backup(pool: &Pool, zip_path: &Path, root: &Path) -> R<Vec<String>> {
    let manifest = read_manifest(zip_path)?;
    if manifest.db_kind != DB_KIND {
        return Err(format!(
            "DB 종류가 다릅니다(백업 {}, 현재 {DB_KIND}).",
            manifest.db_kind
        ));
    }
    let dir = root.join("storage");
    std::fs::create_dir_all(&dir).map_err(e)?;
    let current = dir.join(format!(
        "verify-{}.zip",
        chrono::Utc::now().format("%Y%m%d-%H%M%S%f")
    ));
    let result = match create_backup(pool, &current, root).await {
        Ok(_) => {
            let (a, b) = (zip_path.to_path_buf(), current.clone());
            tokio::task::spawn_blocking(move || compare(&a, &b))
                .await
                .map_err(e)
                .and_then(|r| r)
        }
        Err(err) => Err(err),
    };
    if current.exists() {
        std::fs::remove_file(&current).map_err(|err| {
            format!(
                "임시 덤프를 지우지 못했습니다({err}). 직접 지우세요: {}",
                current.display()
            )
        })?;
    }
    result
}

fn compare(backup: &Path, current: &Path) -> R<Vec<String>> {
    let (bm, cm) = (read_manifest(backup)?, read_manifest(current)?);
    let open = |p: &Path| zip::ZipArchive::new(std::fs::File::open(p).map_err(e)?).map_err(e);
    let (mut ba, mut ca) = (open(backup)?, open(current)?);
    let mut diffs = Vec::new();

    for t in &bm.tables {
        let Some(cur) = cm.tables.iter().find(|c| c.name == t.name) else {
            diffs.push(format!("표 {}: 현재 DB 에 없음", t.name));
            continue;
        };
        // 백업보다 새 스키마에는 컬럼이 더 있을 수 있어 백업에 있는 컬럼만 비교한다
        let picks: Option<Vec<usize>> = t
            .columns
            .iter()
            .map(|c| cur.columns.iter().position(|x| x.name == c.name))
            .collect();
        let Some(picks) = picks else {
            diffs.push(format!("표 {}: 백업의 컬럼이 현재 DB 에 없음", t.name));
            continue;
        };
        let all: Vec<usize> = (0..t.columns.len()).collect();
        let want = row_digests(&mut ba, &t.name, &all)?;
        let have = row_digests(&mut ca, &t.name, &picks)?;
        let (missing, extra) = (surplus(&want, &have), surplus(&have, &want));
        if missing + extra > 0 {
            diffs.push(format!(
                "표 {}: 백업에만 있는 행 {missing}개, 현재 DB 에만 있는 행 {extra}개",
                t.name
            ));
        }
    }

    let (want, have) = (file_digests(&mut ba)?, file_digests(&mut ca)?);
    for (name, digest) in &want {
        match have.get(name) {
            None => diffs.push(format!("파일 {name}: 없음")),
            Some(d) if d != digest => diffs.push(format!("파일 {name}: 내용이 다름")),
            _ => {}
        }
    }
    for name in have.keys().filter(|n| !want.contains_key(*n)) {
        diffs.push(format!("파일 {name}: 백업에 없음"));
    }
    Ok(diffs)
}

/// 행마다 고른 컬럼의 해시와 개수. 행 순서는 DB 정렬 규칙에 따라 다를 수 있어 보지 않는다.
fn row_digests(
    ar: &mut zip::ZipArchive<std::fs::File>,
    table: &str,
    picks: &[usize],
) -> R<BTreeMap<Digest, u64>> {
    let f = ar
        .by_name(&format!("db/{table}.jsonl"))
        .map_err(|_| format!("{table} 덤프가 ZIP 에 없습니다."))?;
    let mut out = BTreeMap::new();
    for line in std::io::BufReader::new(f).lines() {
        let row: Vec<Option<String>> = serde_json::from_str(&line.map_err(e)?).map_err(e)?;
        let cells = picks
            .iter()
            .map(|&i| row.get(i))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| format!("{table}: 컬럼 수가 맞지 않는 행이 있습니다."))?;
        let digest = Sha256::digest(serde_json::to_vec(&cells).map_err(e)?);
        *out.entry(digest.into()).or_insert(0) += 1;
    }
    Ok(out)
}

/// `a` 에는 있고 `b` 에는 모자란 행 수
fn surplus(a: &BTreeMap<Digest, u64>, b: &BTreeMap<Digest, u64>) -> u64 {
    a.iter()
        .map(|(k, n)| n.saturating_sub(b.get(k).copied().unwrap_or(0)))
        .sum()
}

fn file_digests(ar: &mut zip::ZipArchive<std::fs::File>) -> R<BTreeMap<String, Digest>> {
    let mut out = BTreeMap::new();
    for i in 0..ar.len() {
        let mut ent = ar.by_index(i).map_err(e)?;
        let name = ent.name().map_err(e)?.to_string();
        let Some(rel) = name.strip_prefix("files/").filter(|_| !ent.is_dir()) else {
            continue;
        };
        let mut h = Sha256::new();
        std::io::copy(&mut ent, &mut h).map_err(e)?;
        out.insert(rel.to_string(), h.finalize().into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::allowed_file;

    #[test]
    fn allowed_file_paths() {
        assert!(allowed_file("storage/images/a.png"));
        assert!(allowed_file("public/uploads/themes/x/a.css"));
        assert!(!allowed_file("storage/images/../../.env"));
        assert!(!allowed_file("/etc/passwd"));
        assert!(!allowed_file(".env"));
        assert!(!allowed_file("storage/backups/x.zip"));
        assert!(!allowed_file("storage/images//a.png"));
        assert!(!allowed_file("storage/imagesX/a.png"));
        // 윈도우에서만 구분자·드라이브·대체 스트림으로 해석된다
        for rel in [
            "storage/images/..\\..\\..\\.env",
            "storage/images/C:\\x.png",
            "storage/images/a.png:x",
        ] {
            assert_eq!(allowed_file(rel), !cfg!(windows), "{rel}");
        }
    }
}
