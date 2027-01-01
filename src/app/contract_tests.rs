//! 테마·플러그인·웹훅 계약 점검 (이슈 #77).
//! 계약의 기준은 `docs/theme-contract.md`·`docs/plugin-contract.md` 의 표다. 테스트가 표를 읽어 코드와 대조하므로
//! 한쪽만 바꾸면 실패한다. 표를 바꾸는 것은 계약을 바꾸는 것이다(`docs/releasing.md` 의 breaking 기준).

use crate::app::services::{plugin, webhook};
use std::collections::{BTreeMap, BTreeSet};

const THEMES: [&str; 6] = ["dark", "violet", "spring", "plain", "dawn", "bbs"];

fn read(path: &str) -> String {
    let full = format!("{}/{path}", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&full)
        .unwrap_or_else(|e| panic!("{path}: {e}"))
        .replace("\r\n", "\n")
}

/// `<!-- contract:이름 -->` 과 `<!-- /contract -->` 사이
fn section(doc: &str, name: &str) -> String {
    let open = format!("<!-- contract:{name} -->");
    let (_, rest) = doc
        .split_once(&open)
        .unwrap_or_else(|| panic!("문서에 {open} 이 없다"));
    let (body, _) = rest.split_once("<!-- /contract -->").expect("닫는 표시");
    body.to_string()
}

/// 표 각 행의 첫 칸에 있는 코드(백틱 안)
fn first_cells(section: &str) -> Vec<String> {
    let cells: Vec<String> = section
        .lines()
        .filter_map(|l| l.strip_prefix("| `")?.split_once('`'))
        .map(|(cell, _)| cell.to_string())
        .collect();
    assert!(!cells.is_empty(), "빈 계약 표");
    cells
}

/// 언어가 `lang` 인 코드 블록들
fn code_blocks(section: &str, lang: &str) -> Vec<String> {
    section
        .split(&format!("```{lang}\n"))
        .skip(1)
        .map(|s| s.split("```").next().unwrap_or("").to_string())
        .collect()
}

/// 새 테마 예제의 (base.html, style.css)
pub fn example_theme() -> (String, String) {
    let ex = section(&read("docs/theme-contract.md"), "example");
    let one = |lang: &str| {
        let mut blocks = code_blocks(&ex, lang);
        assert_eq!(blocks.len(), 1, "예제의 {lang} 블록은 하나");
        blocks.remove(0)
    };
    (one("html"), one("css"))
}

fn strip_comments(css: &str) -> String {
    let mut out = String::new();
    let mut rest = css;
    while let Some((before, after)) = rest.split_once("/*") {
        out.push_str(before);
        rest = after.split_once("*/").map_or("", |(_, tail)| tail);
    }
    out + rest
}

/// `:root` 에 정의한 변수와 값
fn root_vars(css: &str) -> BTreeMap<String, String> {
    let css = strip_comments(css);
    css.split(":root")
        .skip(1)
        .filter_map(|s| s.split_once('{')?.1.split_once('}'))
        .flat_map(|(body, _)| body.split(';'))
        .filter_map(|d| d.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .filter(|(k, _)| k.starts_with("--"))
        .collect()
}

/// 대체값 없이 쓴 `var(--x)` 이름
fn used_vars(css: &str) -> BTreeSet<String> {
    strip_comments(css)
        .split("var(")
        .skip(1)
        .filter_map(|s| s.split(')').next())
        .filter(|s| !s.contains(','))
        .map(|s| s.trim().to_string())
        .collect()
}

fn luminance(hex: &str) -> Option<f64> {
    let h = hex.strip_prefix('#')?;
    let h = if h.len() == 3 {
        h.chars().flat_map(|c| [c, c]).collect()
    } else {
        h.to_string()
    };
    let ch = |i: usize| {
        let c = f64::from(u8::from_str_radix(h.get(i..i + 2)?, 16).ok()?) / 255.0;
        Some(if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        })
    };
    Some(0.2126 * ch(0)? + 0.7152 * ch(2)? + 0.0722 * ch(4)?)
}

fn contrast(a: &str, b: &str) -> Option<f64> {
    let (a, b) = (luminance(a)?, luminance(b)?);
    Some((a.max(b) + 0.05) / (a.min(b) + 0.05))
}

/// 계약을 어긴 항목. `css` 가 `None` 이면 테마 CSS 가 없는 기본 테마다.
fn violations(base: &str, css: Option<&str>) -> Vec<String> {
    let doc = read("docs/theme-contract.md");
    let mut out = Vec::new();
    for need in first_cells(&section(&doc, "base")) {
        // 테마 CSS 링크는 기본 테마에는 없다
        if css.is_none() && need.contains("theme_asset") {
            continue;
        }
        if !base.contains(&need) {
            out.push(format!("base.html 에 없음: {need}"));
        }
    }
    if let (Some(core), Some(own)) = (
        base.find("/public/css/ainoto.css"),
        base.find("theme_asset("),
    ) {
        if core > own {
            out.push("ainoto.css 를 테마 CSS 보다 먼저 불러야 한다".into());
        }
    }

    let mut vars = root_vars(&read("public/css/ainoto.css"));
    if let Some(css) = css {
        vars.extend(root_vars(css));
        for name in used_vars(css) {
            if !vars.contains_key(&name) {
                out.push(format!("정의하지 않은 변수: {name}"));
            }
        }
    }
    for (fg, bg) in [
        ("--text", "--bg"),
        ("--text", "--surface"),
        ("--muted", "--surface"),
        ("--accent", "--surface"),
        ("--accent-text", "--accent"),
        ("--danger", "--surface"),
        ("--ok", "--surface"),
    ] {
        match contrast(&vars[fg], &vars[bg]) {
            Some(r) if r >= 4.5 => {}
            Some(r) => out.push(format!("명암비 {fg}/{bg} = {r:.2} (4.5 이상이어야 한다)")),
            None => out.push(format!("{fg}·{bg} 는 #rgb 또는 #rrggbb 여야 한다")),
        }
    }
    out
}

#[test]
fn builtin_themes_follow_the_contract() {
    let mut bad = Vec::new();
    let mut check = |name: &str, base: &str, css: Option<&str>| {
        bad.extend(
            violations(base, css)
                .into_iter()
                .map(|v| format!("{name}: {v}")),
        );
    };
    check("default", &read("views/layouts/base.html"), None);
    for t in THEMES {
        check(
            t,
            &read(&format!("views/themes/{t}/layouts/base.html")),
            Some(&read(&format!("public/themes/{t}/css/style.css"))),
        );
    }
    assert!(bad.is_empty(), "계약 위반:\n{}", bad.join("\n"));
}

#[test]
fn documented_example_follows_the_contract() {
    let (base, css) = example_theme();
    assert_eq!(violations(&base, Some(&css)), Vec::<String>::new());
}

/// 점검 자체가 위반을 잡는지 확인한다(항상 통과하는 점검이 되지 않게).
#[test]
fn checker_reports_violations() {
    let (base, _) = example_theme();
    let bad = violations(
        &base.replace("id=\"main-content\"", ""),
        Some(":root { --text: #999; --bg: #fff; } a { color: var(--nope); }"),
    );
    for part in ["main-content", "--nope", "--text/--bg"] {
        assert!(bad.iter().any(|v| v.contains(part)), "{part}: {bad:?}");
    }
}

#[test]
fn documented_css_variables_match_the_core_stylesheet() {
    let doc = read("docs/theme-contract.md");
    let documented: BTreeSet<_> = first_cells(&section(&doc, "vars")).into_iter().collect();
    let core: BTreeSet<_> = root_vars(&read("public/css/ainoto.css"))
        .into_keys()
        .collect();
    assert_eq!(documented, core);
}

#[test]
fn documented_classes_exist_in_the_core_stylesheet() {
    let css = strip_comments(&read("public/css/ainoto.css"));
    let doc = read("docs/theme-contract.md");
    for class in first_cells(&section(&doc, "classes")) {
        let found = css.match_indices(&class).any(|(i, _)| {
            !css[i + class.len()..].starts_with(|c: char| c.is_alphanumeric() || c == '-')
        });
        assert!(found, "{class} 가 ainoto.css 에 없다");
    }
}

/// 이벤트 이름 → 문서에 적은 `data` 키
fn documented_events() -> BTreeMap<String, BTreeSet<String>> {
    let events = section(&read("docs/plugin-contract.md"), "events");
    events
        .lines()
        .filter(|l| l.starts_with("| `"))
        .map(|l| {
            let cols: Vec<&str> = l.split('|').map(str::trim).collect();
            let keys = cols[3].split('`').skip(1).step_by(2).map(String::from);
            (cols[1].trim_matches('`').to_string(), keys.collect())
        })
        .collect()
}

#[test]
fn documented_events_and_slots_match_the_code() {
    let events: BTreeSet<_> = documented_events().into_keys().collect();
    let code: BTreeSet<_> = webhook::EVENTS.iter().map(|(n, _)| n.to_string()).collect();
    assert_eq!(events, code);

    let doc = read("docs/plugin-contract.md");
    let slots: BTreeSet<_> = first_cells(&section(&doc, "slots")).into_iter().collect();
    let code: BTreeSet<_> = plugin::SLOTS.iter().map(|s| s.to_string()).collect();
    assert_eq!(slots, code);
}

/// 실제로 큐에 넣은 본문이 문서와 같은지. 웹훅 통합 테스트가 모든 잡에 대해 부른다.
pub fn assert_documented_payload(payload: &serde_json::Value) {
    let keys = |v: &serde_json::Value| -> BTreeSet<String> {
        v.as_object().expect("객체").keys().cloned().collect()
    };
    let envelope = first_cells(&section(&read("docs/plugin-contract.md"), "envelope"));
    assert_eq!(keys(payload), envelope.into_iter().collect());
    let event = payload["event"].as_str().expect("event");
    let documented = documented_events();
    assert_eq!(
        Some(&keys(&payload["data"])),
        documented.get(event),
        "{event}"
    );
}
