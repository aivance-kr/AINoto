//! 뉴스레터 (이슈 #146). 더블 옵트인(구독 → 확인 메일 → 확인) · 원클릭 해지 · 공개 글 자동 발송.
//! 메일 발송은 기존 `SendMailJob` 을 재사용한다. 토큰은 구독자 단위 난수이며 메일 링크에만 쓴다.

pub use crate::app::models::newsletter::Subscriber;
use crate::app::services::{email_verification as ev, seo};
use crate::framework::db::DbPool;
use crate::framework::dialect;

pub const MAX_EMAIL: usize = 254;
/// 한 번에 발송 큐에 올리는 새 글 수(크론 1회). 나머지는 다음 회차에 이어 처리한다.
pub const POSTS_PER_RUN: i64 = 20;
pub const STATUSES: [&str; 3] = ["pending", "confirmed", "unsubscribed"];

/// 주소 형식이 구독에 쓸 만한가(정규화된 값을 받는다).
pub fn is_valid_email(email: &str) -> bool {
    if email.is_empty() || email.chars().count() > MAX_EMAIL || email.chars().any(char::is_control)
    {
        return false;
    }
    let Some((local, domain)) = email.split_once('@') else {
        return false;
    };
    !local.is_empty()
        && !email.contains(char::is_whitespace)
        && !domain.contains('@')
        && domain.contains('.')
        && !domain.starts_with('.')
        && !domain.ends_with('.')
}

/// 구독 신청. 확인 메일을 보내야 하면 그 토큰을 돌려준다(이미 확인된 주소·경쟁 중복은 `None`).
/// 해지했거나 확인 대기 중인 주소는 새 토큰으로 다시 확인 대기가 된다.
pub async fn subscribe(pool: &DbPool, email: &str) -> Result<Option<String>, sqlx::Error> {
    let token = ev::generate_token();
    let existing: Option<String> =
        dialect::query_scalar("SELECT status FROM newsletter_subscribers WHERE email = ?")
            .bind(email)
            .fetch_optional(pool)
            .await?;
    match existing.as_deref() {
        Some("confirmed") => Ok(None),
        Some(_) => {
            dialect::query(
                "UPDATE newsletter_subscribers SET status = 'pending', confirm_token = ?, \
                 unsubscribed_at = NULL, updated_at = CURRENT_TIMESTAMP WHERE email = ?",
            )
            .bind(&token)
            .bind(email)
            .execute(pool)
            .await?;
            Ok(Some(token))
        }
        None => {
            let res = dialect::query(sqlx::AssertSqlSafe(dialect::insert_ignore(
                "newsletter_subscribers",
                "email, status, confirm_token, unsub_token",
                "?, 'pending', ?, ?",
            )))
            .bind(email)
            .bind(&token)
            .bind(ev::generate_token())
            .execute(pool)
            .await?;
            Ok((res.rows_affected() == 1).then_some(token))
        }
    }
}

/// 확인 링크 처리. 유효한 대기 토큰이면 구독을 확정한다.
pub async fn confirm(pool: &DbPool, token: &str) -> Result<bool, sqlx::Error> {
    if token.is_empty() || token.len() > 64 {
        return Ok(false);
    }
    let res = dialect::query(
        "UPDATE newsletter_subscribers SET status = 'confirmed', confirm_token = NULL, \
         confirmed_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP \
         WHERE confirm_token = ? AND status = 'pending'",
    )
    .bind(token)
    .execute(pool)
    .await?;
    Ok(res.rows_affected() == 1)
}

/// 원클릭 해지. 이미 해지한 경우도 성공으로 본다(멱등). 알 수 없는 토큰만 `false`.
pub async fn unsubscribe(pool: &DbPool, token: &str) -> Result<bool, sqlx::Error> {
    if token.is_empty() || token.len() > 64 {
        return Ok(false);
    }
    dialect::query(
        "UPDATE newsletter_subscribers SET status = 'unsubscribed', confirm_token = NULL, \
         unsubscribed_at = CURRENT_TIMESTAMP, updated_at = CURRENT_TIMESTAMP \
         WHERE unsub_token = ? AND status <> 'unsubscribed'",
    )
    .bind(token)
    .execute(pool)
    .await?;
    let known: Option<i64> =
        dialect::query_scalar("SELECT id FROM newsletter_subscribers WHERE unsub_token = ?")
            .bind(token)
            .fetch_optional(pool)
            .await?;
    Ok(known.is_some())
}

pub async fn count_by_status(pool: &DbPool, status: &str) -> Result<i64, sqlx::Error> {
    dialect::query_scalar("SELECT COUNT(*) FROM newsletter_subscribers WHERE status = ?")
        .bind(status)
        .fetch_one(pool)
        .await
}

pub async fn list(
    pool: &DbPool,
    status: Option<&str>,
    limit: i64,
    offset: i64,
) -> Result<Vec<Subscriber>, sqlx::Error> {
    match status {
        Some(s) => {
            dialect::query_as::<Subscriber>(
                "SELECT * FROM newsletter_subscribers WHERE status = ? ORDER BY id DESC \
                 LIMIT ? OFFSET ?",
            )
            .bind(s)
            .bind(limit)
            .bind(offset)
            .fetch_all(pool)
            .await
        }
        None => {
            dialect::query_as::<Subscriber>(
                "SELECT * FROM newsletter_subscribers ORDER BY id DESC LIMIT ? OFFSET ?",
            )
            .bind(limit)
            .bind(offset)
            .fetch_all(pool)
            .await
        }
    }
}

pub async fn delete(pool: &DbPool, id: i64) -> Result<(), sqlx::Error> {
    dialect::query("DELETE FROM newsletter_subscribers WHERE id = ?")
        .bind(id)
        .execute(pool)
        .await
        .map(|_| ())
}

/// 확정된 구독자 한 쪽(`id` 커서). 발송 잡이 페이지 단위로 훑는다.
pub async fn confirmed_after(
    pool: &DbPool,
    after_id: i64,
    limit: i64,
) -> Result<Vec<Subscriber>, sqlx::Error> {
    dialect::query_as::<Subscriber>(
        "SELECT * FROM newsletter_subscribers WHERE status = 'confirmed' AND id > ? \
         ORDER BY id LIMIT ?",
    )
    .bind(after_id)
    .bind(limit)
    .fetch_all(pool)
    .await
}

/// 아직 발송 큐에 올리지 않은 공개 글을 골라 선점하고 id 목록을 돌려준다.
/// `newsletter_posts` 에 먼저 넣은 쪽만 가져가므로 여러 인스턴스가 돌아도 글당 한 번만 올라간다.
pub async fn claim_new_posts(pool: &DbPool) -> Result<Vec<i64>, sqlx::Error> {
    let sql = format!(
        "SELECT p.id FROM posts p JOIN boards b ON b.id = p.board_id \
         WHERE {} AND NOT EXISTS (SELECT 1 FROM newsletter_posts n WHERE n.post_id = p.id) \
         ORDER BY p.id LIMIT {POSTS_PER_RUN}",
        seo::public_post_cond()
    );
    let ids: Vec<i64> = dialect::query_scalar(sqlx::AssertSqlSafe(sql.as_str()))
        .fetch_all(pool)
        .await?;
    let mut claimed = Vec::new();
    for id in ids {
        let res = dialect::query(sqlx::AssertSqlSafe(dialect::insert_ignore(
            "newsletter_posts",
            "post_id",
            "?",
        )))
        .bind(id)
        .execute(pool)
        .await?;
        if res.rows_affected() == 1 {
            claimed.push(id);
        }
    }
    Ok(claimed)
}

fn link(base: &str, path: &str, token: &str) -> String {
    format!("{}{path}?token={token}", base.trim_end_matches('/'))
}

/// 구독 확인 메일(제목, 본문)
pub fn confirm_mail(base: &str, site: &str, token: &str) -> (String, String) {
    (
        format!("[{site}] 뉴스레터 구독을 확인해 주세요"),
        format!(
            "{site} 뉴스레터 구독 신청을 받았습니다.\n\n아래 링크를 열면 구독이 완료됩니다.\n\n{}\n\n\
             본인이 신청하지 않았다면 이 메일을 무시해 주세요. 링크를 열기 전에는 구독되지 않습니다.",
            link(base, "/newsletter/confirm", token)
        ),
    )
}

/// 새 글 알림 메일(제목, 본문). 본문에는 해지 링크를 넣는다.
pub fn post_mail(
    base: &str,
    site: &str,
    title: &str,
    post_path: &str,
    unsub_token: &str,
) -> (String, String) {
    (
        format!("[{site}] 새 글: {title}"),
        format!(
            "{title}\n\n{}{post_path}\n\n--\n구독 해지: {}",
            base.trim_end_matches('/'),
            link(base, "/newsletter/unsubscribe", unsub_token)
        ),
    )
}

/// CSV 셀. 따옴표를 겹치고, 스프레드시트가 수식으로 읽을 시작 문자는 `'` 로 막는다.
fn csv_cell(v: &str) -> String {
    let v = if v.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        format!("'{v}")
    } else {
        v.to_string()
    };
    format!("\"{}\"", v.replace('"', "\"\""))
}

/// 구독자 CSV(UTF-8 BOM 포함: 엑셀에서 한글 헤더가 깨지지 않게)
pub fn to_csv(rows: &[Subscriber]) -> String {
    let mut out = String::from("\u{feff}email,status,confirmed_at,unsubscribed_at,created_at\r\n");
    let t = |d: Option<chrono::DateTime<chrono::Utc>>| {
        d.map(|d| d.format("%Y-%m-%d %H:%M:%S").to_string())
            .unwrap_or_default()
    };
    for r in rows {
        out.push_str(&format!(
            "{},{},{},{},{}\r\n",
            csv_cell(&r.email),
            csv_cell(&r.status),
            csv_cell(&t(r.confirmed_at)),
            csv_cell(&t(r.unsubscribed_at)),
            csv_cell(&t(Some(r.created_at))),
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::schema_tests::{with_schema, MIGRATOR};

    #[test]
    fn email_validation() {
        assert!(is_valid_email("a@b.co"));
        assert!(!is_valid_email(""));
        assert!(!is_valid_email("a@b"));
        assert!(!is_valid_email("a b@c.com"));
        assert!(!is_valid_email("@c.com"));
        assert!(!is_valid_email("a@@c.com"));
        assert!(!is_valid_email("a@c.com\nBcc: x@y.z"));
    }

    #[test]
    fn csv_escapes_quotes_and_formulas() {
        assert_eq!(csv_cell("a\"b"), "\"a\"\"b\"");
        assert_eq!(csv_cell("=1+1"), "\"'=1+1\"");
    }

    #[test]
    fn mails_carry_links() {
        let (_, body) = confirm_mail("https://x.kr/", "S", "tok");
        assert!(body.contains("https://x.kr/newsletter/confirm?token=tok"));
        let (subject, body) = post_mail("https://x.kr", "S", "제목", "/b/free/3", "u1");
        assert!(subject.contains("제목"));
        assert!(body.contains("https://x.kr/b/free/3"));
        assert!(body.contains("https://x.kr/newsletter/unsubscribe?token=u1"));
    }

    #[tokio::test]
    async fn double_opt_in_and_unsubscribe_flow() {
        with_schema(|pool| async move {
            MIGRATOR.run(&pool).await.unwrap();
            let t1 = subscribe(&pool, "a@b.co").await.unwrap().unwrap();
            // 확인 전에는 발송 대상이 아니다
            assert!(confirmed_after(&pool, 0, 10).await.unwrap().is_empty());
            assert!(!confirm(&pool, "wrong").await.unwrap());
            assert!(confirm(&pool, &t1).await.unwrap());
            // 같은 링크는 한 번만 쓸 수 있고, 확정된 주소에는 다시 메일을 보내지 않는다
            assert!(!confirm(&pool, &t1).await.unwrap());
            assert!(subscribe(&pool, "a@b.co").await.unwrap().is_none());
            let subs = confirmed_after(&pool, 0, 10).await.unwrap();
            assert_eq!(subs.len(), 1);
            // 원클릭 해지(멱등)
            let u = subs[0].unsub_token.clone();
            assert!(unsubscribe(&pool, &u).await.unwrap());
            assert!(unsubscribe(&pool, &u).await.unwrap());
            assert!(!unsubscribe(&pool, "nope").await.unwrap());
            assert!(confirmed_after(&pool, 0, 10).await.unwrap().is_empty());
            // 해지 후 재구독은 새 확인을 거친다
            let t2 = subscribe(&pool, "a@b.co").await.unwrap().unwrap();
            assert_ne!(t1, t2);
            assert!(confirm(&pool, &t2).await.unwrap());
            assert_eq!(count_by_status(&pool, "confirmed").await.unwrap(), 1);
        })
        .await;
    }

    #[tokio::test]
    async fn claims_each_public_post_once() {
        with_schema(|pool| async move {
            MIGRATOR.run(&pool).await.unwrap();
            // 기존 글은 마이그레이션이 채워 두므로 비어 있어야 한다
            assert!(claim_new_posts(&pool).await.unwrap().is_empty());
            let board = crate::framework::dialect::insert_id(
                "INSERT INTO boards (slug, name, per_page) VALUES ('nl', 'NL', 20)",
            )
            .fetch(&pool)
            .await
            .unwrap() as i64;
            let user = crate::framework::dialect::insert_id(
                "INSERT INTO users (email, password_hash, nickname) VALUES ('u@t.dev', 'x', 'u')",
            )
            .fetch(&pool)
            .await
            .unwrap() as i64;
            let mut ids = Vec::new();
            for secret in [false, true] {
                ids.push(
                    crate::framework::dialect::insert_id(
                        "INSERT INTO posts (board_id, user_id, title, content, summary, is_secret) \
                         VALUES (?, ?, 't', 'c', 's', ?)",
                    )
                    .bind(board)
                    .bind(user)
                    .bind(secret)
                    .fetch(&pool)
                    .await
                    .unwrap() as i64,
                );
            }
            // 공개 글만, 그리고 한 번만
            assert_eq!(claim_new_posts(&pool).await.unwrap(), vec![ids[0]]);
            assert!(claim_new_posts(&pool).await.unwrap().is_empty());
        })
        .await;
    }
}
