//! 운영자 사이트 설정 (이슈 #153): 사이트명·로고·푸터·SNS·업로드 한도·IndexNow 키. 인증은 `/admin` 그룹의 AdminFilter 가 맡는다.

use crate::app::jobs::index_now;
use crate::app::services::{aivoca, seo, site, upload};
use crate::framework::core::{AppResult, Ctx};
use serde::Serialize;

const BASE: &str = "/admin/settings";

#[derive(Serialize)]
struct LimitRow {
    key: &'static str,
    label: &'static str,
    value: String,
    fallback: u64,
    max: u64,
}

fn limit_max(l: &site::Limit) -> u64 {
    if l.body_bound {
        crate::framework::config::AppConfig::get().max_body_mb as u64
    } else {
        site::MAX_LIMIT
    }
}

#[derive(Serialize)]
struct SnsRow {
    n: usize,
    label: String,
    url: String,
}

async fn back(ctx: &Ctx, kind: &str, msg: &str) -> AppResult {
    ctx.session.set_flashdata(kind, msg).await?;
    ctx.redirect(BASE)
}

pub async fn index(ctx: Ctx) -> AppResult {
    let s = site::load(&ctx.db).await?;
    let sns_rows: Vec<SnsRow> = (0..site::MAX_SNS)
        .map(|i| SnsRow {
            n: i + 1,
            label: s.sns.get(i).map(|l| l.label.clone()).unwrap_or_default(),
            url: s.sns.get(i).map(|l| l.url.clone()).unwrap_or_default(),
        })
        .collect();
    let limit_rows: Vec<LimitRow> = site::LIMITS
        .iter()
        .map(|l| LimitRow {
            key: l.key,
            label: l.label,
            value: s.options.get(l.key).cloned().unwrap_or_default(),
            fallback: site::limit_fallback(l),
            max: limit_max(l),
        })
        .collect();
    ctx.view(
        "admin/site/index.html",
        minijinja::context! {
            s => minijinja::context! {
                site_name => s.site_name,
                logo_url => s.logo_url,
                footer_text => s.footer_text,
            },
            sns_rows,
            limit_rows,
            indexnow_key => s.options.get(site::KEY_INDEXNOW),
            aivoca => minijinja::context! {
                enabled => s.options.get(site::KEY_AIVOCA_ENABLED).is_some_and(|v| v == "1"),
                server_url => s.options.get(site::KEY_AIVOCA_SERVER_URL),
                site_key => s.options.get(site::KEY_AIVOCA_SITE_KEY),
                has_secret => aivoca::secret().is_some(),
            },
            default_name => crate::framework::config::AppConfig::get().app_name.clone(),
        },
    )
}

pub async fn update(ctx: Ctx) -> AppResult {
    let get = |k: &str| ctx.post(k).map_or("", |s| s.as_str()).to_string();

    let name_raw = get("site_name");
    let name = if name_raw.trim().is_empty() {
        None
    } else {
        match site::validate_site_name(&name_raw) {
            Ok(v) => Some(v),
            Err(m) => return back(&ctx, "error", m).await,
        }
    };
    let footer = match site::validate_footer(&get("footer_text")) {
        Ok(v) => v,
        Err(m) => return back(&ctx, "error", m).await,
    };
    let pairs: Vec<(String, String)> = (1..=site::MAX_SNS)
        .map(|i| (get(&format!("sns_label_{i}")), get(&format!("sns_url_{i}"))))
        .collect();
    let sns = match site::validate_sns(&pairs) {
        Ok(v) => v,
        Err(m) => return back(&ctx, "error", m).await,
    };
    let mut options: Vec<(&str, Option<String>)> = vec![];
    for l in &site::LIMITS {
        let max = limit_max(l);
        match site::validate_limit(&get(l.key), max) {
            Ok(v) => options.push((l.key, v)),
            Err(()) => {
                let msg = format!("{}: 1~{max} 사이의 숫자를 입력하세요.", l.label);
                return back(&ctx, "error", &msg).await;
            }
        }
    }
    let indexnow = get(site::KEY_INDEXNOW).trim().to_string();
    if !indexnow.is_empty() && !index_now::valid_key(&indexnow) {
        return back(
            &ctx,
            "error",
            "IndexNow 키는 8~128자의 영문·숫자·- 만 쓸 수 있습니다.",
        )
        .await;
    }
    options.push((site::KEY_INDEXNOW, Some(indexnow)));
    let server_url = match aivoca::validate_server_url(&get(site::KEY_AIVOCA_SERVER_URL)) {
        Ok(v) => v,
        Err(m) => return back(&ctx, "error", m).await,
    };
    let site_key = match aivoca::validate_site_key(&get(site::KEY_AIVOCA_SITE_KEY)) {
        Ok(v) => v,
        Err(m) => return back(&ctx, "error", m).await,
    };
    let aivoca_on = get(site::KEY_AIVOCA_ENABLED) == "1";
    if aivoca_on {
        let missing = aivoca::missing(server_url.as_deref(), site_key.as_deref());
        if !missing.is_empty() {
            let msg = format!(
                "AIVoca 채팅 위젯을 켜려면 다음 설정이 필요합니다: {}",
                missing.join(", ")
            );
            return back(&ctx, "error", &msg).await;
        }
    }
    options.push((site::KEY_AIVOCA_ENABLED, aivoca_on.then(|| "1".to_string())));
    options.push((site::KEY_AIVOCA_SERVER_URL, server_url));
    options.push((site::KEY_AIVOCA_SITE_KEY, site_key));
    let new_logo = ctx.file("logo").filter(|f| !f.filename.is_empty());
    if let Some(f) = new_logo {
        if let Err(m) = site::validate_logo(f) {
            return back(&ctx, "error", &m).await;
        }
    }
    let remove_logo = !get("remove_logo").is_empty();

    // 검증을 모두 통과했다. 이제부터 저장
    let old_logo = site::load(&ctx.db).await?.logo_url;
    let logo_change: Option<Option<String>> = match new_logo {
        Some(f) => Some(Some(f.store("uploads/site").await?)),
        None if remove_logo => Some(None),
        None => None,
    };
    site::set_setting(&ctx.db, site::KEY_SITE_NAME, name.as_deref()).await?;
    site::set_setting(&ctx.db, site::KEY_FOOTER, Some(&footer)).await?;
    let sns_json = if sns.is_empty() {
        None
    } else {
        Some(
            serde_json::to_string(&sns)
                .map_err(|e| crate::framework::core::AppError::msg(e.to_string()))?,
        )
    };
    site::set_setting(&ctx.db, site::KEY_SNS, sns_json.as_deref()).await?;
    for (key, value) in &options {
        site::set_setting(&ctx.db, key, value.as_deref()).await?;
    }
    if let Some(change) = &logo_change {
        site::set_setting(&ctx.db, site::KEY_LOGO, change.as_deref()).await?;
        if let Some(old) = old_logo {
            upload::remove_disk(&old).await;
        }
    }
    site::refresh(&ctx.db).await?;
    seo::forget_caches(&ctx).await;
    back(&ctx, "success", "사이트 설정을 저장했습니다.").await
}
