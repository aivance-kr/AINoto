//! 운영 점검 알림 (이슈 #137). 점검 항목이 정상에서 주의로 바뀌면 운영자에게 메일을 한 통 보낸다.
//!
//! 직전 상태는 `ops_health_states` 에 둔다. `ok → warn` UPDATE 에 성공한 쪽만 보내므로 재시작하거나
//! 인스턴스가 여럿이어도 한 번만 나간다. 상태를 바꾼 뒤 큐에 넣기 전에 프로세스가 죽으면
//! 그 알림은 보내지 않는다(중복보다 누락을 택한다).

use crate::app::jobs::send_mail::SendMailJob;
use crate::app::services::ops_health::{self, Check, Level};
use crate::app::services::{mailer, newsletter, seo, site};
use crate::framework::db::DbPool;
use crate::framework::dialect;

/// 알림 받을 주소. 꺼져 있거나 주소가 없거나 메일을 쓰지 않는 설치면 `None`.
pub fn recipient() -> Option<String> {
    if mailer::is_offline() {
        return None;
    }
    recipient_from(
        std::env::var("OPS_ALERT").ok().as_deref(),
        std::env::var("OPS_ALERT_EMAIL").ok().as_deref(),
    )
}

fn recipient_from(switch: Option<&str>, email: Option<&str>) -> Option<String> {
    if matches!(
        switch.unwrap_or("").trim().to_ascii_lowercase().as_str(),
        "false" | "0" | "off" | "no"
    ) {
        return None;
    }
    let email = email.unwrap_or("").trim();
    if email.is_empty() {
        return None;
    }
    if !newsletter::is_valid_email(email) {
        tracing::warn!("OPS_ALERT_EMAIL 형식이 올바르지 않아 운영 점검 알림을 보내지 않습니다");
        return None;
    }
    Some(email.to_string())
}

/// 크론: 점검을 실행하고 새로 주의가 된 항목이 있으면 보낼 메일을 돌려준다.
pub async fn run(db: &DbPool) -> Result<Option<SendMailJob>, sqlx::Error> {
    let Some(to) = recipient() else {
        return Ok(None);
    };
    let checks = ops_health::checks(db).await;
    let turned = newly_warned(db, &checks).await?;
    Ok((!turned.is_empty()).then(|| mail(to, &turned)))
}

/// 상태를 저장하고 이번에 정상에서 주의로 바뀐 항목만 돌려준다.
/// "확인 불가" 와 "해당 없음" 은 상태를 건드리지 않는다: 일시적인 조회 실패로 메일이 나가거나,
/// 주의가 이어지는 중에 정상으로 돌아온 것처럼 보여 다시 보내는 일이 없다.
pub async fn newly_warned<'a>(
    db: &DbPool,
    checks: &'a [Check],
) -> Result<Vec<&'a Check>, sqlx::Error> {
    let mut turned = Vec::new();
    for check in checks.iter().filter(|c| !c.unknown) {
        let (level, previous) = match check.level {
            Level::Ok => ("ok", "warn"),
            Level::Warn => ("warn", "ok"),
            Level::None => continue,
        };
        // 처음 보는 항목은 기준만 남긴다(설치 직후의 "백업 없음" 등). 비교할 직전 상태가 없다
        dialect::query(sqlx::AssertSqlSafe(dialect::insert_ignore(
            "ops_health_states",
            "name, level",
            "?, ?",
        )))
        .bind(check.name)
        .bind(level)
        .execute(db)
        .await?;
        let changed =
            dialect::query("UPDATE ops_health_states SET level = ? WHERE name = ? AND level = ?")
                .bind(level)
                .bind(check.name)
                .bind(previous)
                .execute(db)
                .await?
                .rows_affected()
                == 1;
        if changed && check.level == Level::Warn {
            turned.push(check);
        }
    }
    Ok(turned)
}

fn mail(to: String, turned: &[&Check]) -> SendMailJob {
    let names: Vec<_> = turned.iter().map(|c| c.name).collect();
    let items: String = turned
        .iter()
        .map(|c| format!("- {}: {}\n  {}\n", c.name, c.value, c.note))
        .collect();
    SendMailJob {
        to,
        subject: format!(
            "[{}] 운영 점검 주의: {}",
            site::site_name(),
            names.join(", ")
        ),
        body: format!(
            "운영 점검에서 아래 항목이 주의로 바뀌었습니다.\n\n{items}\n\
             대시보드에서 확인하세요: {}/admin\n\n\
             정상으로 돌아올 때까지 같은 항목은 다시 알리지 않습니다.\n",
            seo::site_base_url().trim_end_matches('/')
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recipient_needs_valid_address_and_switch_on() {
        let to = Some(" ops@example.com ");
        assert_eq!(recipient_from(None, to).as_deref(), Some("ops@example.com"));
        assert!(recipient_from(Some("true"), to).is_some());
        for off in ["false", "0", "OFF", " no "] {
            assert_eq!(recipient_from(Some(off), to), None, "{off}");
        }
        for bad in [None, Some(""), Some("  "), Some("ops")] {
            assert_eq!(recipient_from(None, bad), None, "{bad:?}");
        }
    }

    #[test]
    fn mail_lists_every_turned_item_in_one_message() {
        let (a, b) = (
            Check::new("디스크 여유", true, "1%".into(), "부족"),
            Check::new("실패한 작업", true, "2건".into(), "실패"),
        );
        let m = mail("ops@example.com".into(), &[&a, &b]);
        assert_eq!(m.to, "ops@example.com");
        assert!(m
            .subject
            .ends_with("운영 점검 주의: 디스크 여유, 실패한 작업"));
        assert!(m.body.contains("- 디스크 여유: 1%"));
        assert!(m.body.contains("- 실패한 작업: 2건"));
        assert!(m.body.contains("/admin\n"));
    }
}
