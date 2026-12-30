//! 앱 리소스 등록: `views/`·`public/`·`migrations/` 를 이 앱 바이너리에 내장해 프레임워크에 넘긴다.
//! (디버그 빌드는 디스크에서 읽으므로 내장분은 릴리즈 빌드에서만 쓰인다.)

use aileno::resources::{self, Resources};
use rust_embed::RustEmbed;
use sqlx::migrate::Migrator;

#[derive(RustEmbed)]
#[folder = "views/"]
struct EmbeddedViews;

#[derive(RustEmbed)]
#[folder = "public/"]
struct EmbeddedPublic;

// 마이그레이션은 DB 방언별 디렉터리를 쓴다(MariaDB 는 MySQL 것을 그대로 쓴다).
#[cfg(feature = "mysql")]
static MIGRATOR: Migrator = sqlx::migrate!("./migrations");
#[cfg(feature = "postgres")]
static MIGRATOR: Migrator = sqlx::migrate!("./migrations-postgres");
#[cfg(feature = "sqlite")]
static MIGRATOR: Migrator = sqlx::migrate!("./migrations-sqlite");

pub fn register() {
    resources::register(Resources {
        view: |name| EmbeddedViews::get(name).map(|f| f.data),
        public: |path| EmbeddedPublic::get(path).map(|f| f.data),
        migrator: &MIGRATOR,
        seeder: Some(|name, db| Box::pin(crate::app::database::seeds::run_seeder(name, db))),
    });
}
