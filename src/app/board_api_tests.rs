//! 레거시 `tb_*` 읽기 API 의 비밀글 노출 방지 테스트. 테이블은 마이그레이션에 없어 필요한 열만 만든다.

use crate::app::login_tests::with_app;
use crate::framework::db::DbPool;

async fn seed(pool: &DbPool) {
    for sql in [
        "CREATE TABLE tb_bbs (idx INT UNSIGNED PRIMARY KEY, bbs_id VARCHAR(50) NOT NULL)",
        "CREATE TABLE tb_bbs_setting (bbs_idx INT UNSIGNED NOT NULL, parameter VARCHAR(50) NOT NULL, value TEXT)",
        "CREATE TABLE tb_users (idx INT UNSIGNED PRIMARY KEY, nickname VARCHAR(50))",
        "CREATE TABLE tb_bbs_hit (bbs_idx INT UNSIGNED, article_idx INT UNSIGNED, hit INT UNSIGNED)",
        "CREATE TABLE tb_bbs_article (idx INT UNSIGNED PRIMARY KEY, bbs_idx INT UNSIGNED NOT NULL, \
         user_idx INT UNSIGNED NOT NULL, title VARCHAR(255) NOT NULL, \
         comment_count INT UNSIGNED NOT NULL DEFAULT 0, vote_count INT UNSIGNED NOT NULL DEFAULT 0, \
         is_notice TINYINT UNSIGNED NOT NULL DEFAULT 0, is_secret TINYINT UNSIGNED NOT NULL DEFAULT 0, \
         is_deleted TINYINT UNSIGNED NOT NULL DEFAULT 0, timestamp_insert INT UNSIGNED NOT NULL DEFAULT 0) \
         DEFAULT CHARSET=utf8mb4",
        "INSERT INTO tb_bbs VALUES (1, 'free')",
        "INSERT INTO tb_bbs_setting VALUES (1, 'bbs_used', '1'), \
         (1, 'bbs_allow_group_view_list', 'a:1:{i:0;s:1:\"0\";}')",
        "INSERT INTO tb_users VALUES (1, 'writer')",
        "INSERT INTO tb_bbs_article (idx, bbs_idx, user_idx, title, is_secret) VALUES \
         (1, 1, 1, 'open salary talk', 0), (2, 1, 1, 'hidden salary 5000', 1)",
    ] {
        crate::framework::dialect::query(sql).execute(pool).await.unwrap();
    }
}

#[tokio::test]
async fn list_masks_secret_titles() {
    with_app(|mut c, pool| async move {
        seed(&pool).await;
        let r = c.get("/api/v1/boards/free/articles").await;
        assert_eq!(r.status, 200, "{}", r.body);
        assert!(!r.body.contains("hidden salary"), "{}", r.body);
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        // 비밀글도 목록과 건수에는 남고 제목만 가린다(웹 목록과 같다)
        assert_eq!(v["meta"]["total"], 2);
        assert_eq!(v["data"][0]["title"], "비밀글");
        assert_eq!(v["data"][0]["is_secret"], 1);
        assert_eq!(v["data"][1]["title"], "open salary talk");
    })
    .await;
}

#[tokio::test]
async fn keyword_search_does_not_reveal_secret_posts() {
    with_app(|mut c, pool| async move {
        seed(&pool).await;
        // 제목을 한 글자씩 맞혀 보는 탐색을 막으려면 결과와 건수 모두에서 빠져야 한다
        let r = c.get("/api/v1/boards/free/articles?keyword=salary").await;
        let v: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(v["meta"]["total"], 1);
        assert_eq!(v["data"].as_array().unwrap().len(), 1);
        assert_eq!(v["data"][0]["idx"], 1);
    })
    .await;
}
