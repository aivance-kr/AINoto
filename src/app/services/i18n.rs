//! 다국어(i18n, 이슈 #147). 번역 파일 조회·폴백, 경로 접두사(`/en`) 파싱, 뷰 `t()` 함수.
//! 설계: docs/superpowers/specs/2026-12-15-ainoto-i18n-design.md

// 라우트·뷰 연결은 2단계 PR에서 붙는다. 그전까지 미사용 경고를 막는다.
#![allow(dead_code)]

use crate::framework::core::{AppResult, Ctx};
use crate::framework::view_globals;
use minijinja::value::{Kwargs, Value};
use serde::Serialize;
use std::{collections::BTreeMap, collections::HashMap, sync::LazyLock};

/// 기본 언어. 접두사 없는 URL과 번역 폴백에 쓴다.
pub const DEFAULT_LANG: &str = "ko";
/// 지원 언어(기본 언어 포함). 기본 언어 외에는 `/<lang>` 접두사를 쓴다.
pub const SUPPORTED: &[&str] = &["ko", "en"];

type Catalog = HashMap<String, String>;

fn parse_catalog(raw: &str) -> Catalog {
    serde_json::from_str(raw).unwrap_or_else(|e| {
        tracing::error!(error = %e, "번역 파일 파싱 실패: 빈 사전 사용");
        Catalog::new()
    })
}

// 번역 파일은 컴파일 때 바이너리에 내장한다(런타임 파일 없음).
static CATALOGS: LazyLock<HashMap<&'static str, Catalog>> = LazyLock::new(|| {
    HashMap::from([
        (
            "ko",
            parse_catalog(include_str!("../../../locales/ko.json")),
        ),
        (
            "en",
            parse_catalog(include_str!("../../../locales/en.json")),
        ),
    ])
});

/// 요청 경로의 언어. `/en`, `/en/...` 는 `en`, 나머지(`/entry` 포함)는 기본 언어.
pub fn lang_of_path(path: &str) -> &'static str {
    for lang in SUPPORTED.iter().filter(|l| **l != DEFAULT_LANG) {
        if let Some(rest) = path.strip_prefix('/').and_then(|p| p.strip_prefix(*lang)) {
            if rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') {
                return lang;
            }
        }
    }
    DEFAULT_LANG
}

/// 언어 접두사를 뗀 경로(쿼리 유지). `/en` → `/`, `/en/b/x?p=2` → `/b/x?p=2`.
pub fn strip_lang(path: &str) -> String {
    let lang = lang_of_path(path);
    if lang == DEFAULT_LANG {
        return path.to_string();
    }
    let rest = &path[1 + lang.len()..];
    if rest.is_empty() {
        "/".to_string()
    } else if rest.starts_with('?') {
        format!("/{rest}")
    } else {
        rest.to_string()
    }
}

/// 경로를 지정 언어로 바꾼다(언어 전환 링크). 지원하지 않는 언어는 기본 언어로 처리한다.
pub fn with_lang(path: &str, lang: &str) -> String {
    let base = strip_lang(path);
    if lang == DEFAULT_LANG || !SUPPORTED.contains(&lang) {
        return base;
    }
    if base == "/" {
        format!("/{lang}")
    } else if base.starts_with("/?") {
        format!("/{lang}{}", &base[1..])
    } else {
        format!("/{lang}{base}")
    }
}

/// 번역 조회. 해당 언어 → 기본 언어 → 키 문자열 순으로 폴백한다(빈 문자열·에러 없음).
/// `{name}` 자리표시자는 `params` 로 치환한다.
pub fn translate(lang: &str, key: &str, params: &[(String, String)]) -> String {
    let found = CATALOGS
        .get(lang)
        .and_then(|c| c.get(key))
        .or_else(|| CATALOGS.get(DEFAULT_LANG).and_then(|c| c.get(key)));
    let mut out = match found {
        Some(s) => s.clone(),
        None => {
            tracing::warn!(key, lang, "번역 키 없음");
            key.to_string()
        }
    };
    apply_params(&mut out, params);
    out
}

fn apply_params(text: &mut String, params: &[(String, String)]) {
    for (k, v) in params {
        *text = text.replace(&format!("{{{k}}}"), v);
    }
}

/// 뷰 전역 함수 `t(lang, key, name=value, ..)` 를 등록한다. 부팅 때 한 번 호출한다.
pub fn register() {
    view_globals::set(
        "t",
        Value::from_function(|lang: &str, key: &str, kwargs: Kwargs| -> String {
            let params: Vec<(String, String)> = kwargs
                .args()
                .filter_map(|k| {
                    let v = kwargs.get::<Value>(k).ok()?;
                    Some((k.to_string(), v.to_string()))
                })
                .collect();
            translate(lang, key, &params)
        }),
    );
}

/// `ctx.view` 대신 쓰는 렌더 헬퍼. 요청 경로에서 뽑은 `lang` 을 뷰 데이터에 넣는다
/// (컨트롤러가 `lang` 을 직접 넘기면 그 값이 우선).
pub fn render<S: Serialize>(ctx: &Ctx, template: &str, data: S) -> AppResult {
    let mut vars: BTreeMap<String, Value> = BTreeMap::new();
    vars.insert("lang".into(), Value::from(lang_of_path(&ctx.path)));
    let user = Value::from_serialize(&data);
    if let Ok(keys) = user.try_iter() {
        for k in keys {
            if let (Some(name), Ok(v)) = (k.as_str(), user.get_item(&k)) {
                vars.insert(name.to_string(), v);
            }
        }
    }
    ctx.view(template, vars)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lang_of_path_detects_prefix_only_on_segment_boundary() {
        assert_eq!(lang_of_path("/en"), "en");
        assert_eq!(lang_of_path("/en/b/news"), "en");
        assert_eq!(lang_of_path("/en?x=1"), "en");
        assert_eq!(lang_of_path("/"), "ko");
        assert_eq!(lang_of_path("/b/en"), "ko");
        assert_eq!(lang_of_path("/entry"), "ko");
        assert_eq!(lang_of_path("/ko/x"), "ko");
    }

    #[test]
    fn strip_lang_keeps_query_and_root() {
        assert_eq!(strip_lang("/en"), "/");
        assert_eq!(strip_lang("/en?p=2"), "/?p=2");
        assert_eq!(strip_lang("/en/b/x?p=2"), "/b/x?p=2");
        assert_eq!(strip_lang("/b/x"), "/b/x");
        assert_eq!(strip_lang("/entry"), "/entry");
    }

    #[test]
    fn with_lang_switches_prefix() {
        assert_eq!(with_lang("/b/x?p=2", "en"), "/en/b/x?p=2");
        assert_eq!(with_lang("/en/b/x?p=2", "ko"), "/b/x?p=2");
        assert_eq!(with_lang("/", "en"), "/en");
        assert_eq!(with_lang("/?q=1", "en"), "/en?q=1");
        assert_eq!(with_lang("/en", "ko"), "/");
        assert_eq!(with_lang("/en/b/x", "en"), "/en/b/x");
        assert_eq!(with_lang("/b/x", "fr"), "/b/x");
    }

    #[test]
    fn translate_uses_language_then_default_then_key() {
        assert_eq!(translate("en", "common.home", &[]), "Home");
        assert_eq!(translate("ko", "common.home", &[]), "홈");
        assert_eq!(translate("fr", "common.home", &[]), "홈");
        assert_eq!(translate("en", "no.such.key", &[]), "no.such.key");
    }

    #[test]
    fn apply_params_replaces_placeholders() {
        let mut text = "{n}개 중 {m}".to_string();
        apply_params(
            &mut text,
            &[("n".into(), "3".into()), ("m".into(), "x".into())],
        );
        assert_eq!(text, "3개 중 x");
    }

    #[test]
    fn catalogs_have_same_keys() {
        let ko: std::collections::BTreeSet<_> = CATALOGS["ko"].keys().collect();
        let en: std::collections::BTreeSet<_> = CATALOGS["en"].keys().collect();
        assert_eq!(ko, en, "ko/en 번역 키가 서로 달라서는 안 된다");
        assert!(!ko.is_empty());
    }

    #[test]
    fn t_function_is_callable_from_templates() {
        register();
        let mut env = minijinja::Environment::new();
        env.add_template(
            "a",
            r#"{{ t("en", "common.home") }}|{{ t(lang, "common.login") }}"#,
        )
        .unwrap();
        let globals = view_globals::all();
        let t = globals.iter().find(|(k, _)| k == "t").unwrap().1.clone();
        let ctx = minijinja::context! { t => t, lang => "en" };
        let out = env.get_template("a").unwrap().render(ctx).unwrap();
        assert_eq!(out, "Home|Log in");
        view_globals::remove("t");
    }
}
