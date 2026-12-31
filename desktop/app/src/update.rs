//! 새 버전 안내. 내려받거나 설치하지 않고 릴리즈 페이지만 연다.

use semver::Version;

const TAG_PREFIX: &str = "desk-v";
const RELEASES: &str = "https://github.com/aivance-kr/AINoto/releases/tag";

/// 릴리즈 태그 중 `current` 보다 새로운 Desk 버전. 서버 릴리즈(`v*`)는 보지 않는다.
///
/// 정식 버전을 쓰는 사람에게는 베타를 권하지 않는다.
pub fn newest(current: &str, tags: &[String]) -> Option<String> {
    let current = Version::parse(current).ok()?;
    tags.iter()
        .filter_map(|tag| Version::parse(tag.strip_prefix(TAG_PREFIX)?).ok())
        .filter(|v| *v > current && (v.pre.is_empty() || !current.pre.is_empty()))
        .max()
        .map(|v| v.to_string())
}

/// 화면이 넘긴 값이 버전일 때만 주소를 만든다.
pub fn page(version: &str) -> Option<String> {
    let version = Version::parse(version).ok()?;
    Some(format!("{RELEASES}/{TAG_PREFIX}{version}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn newest_of(current: &str, tags: &[&str]) -> Option<String> {
        let tags: Vec<_> = tags.iter().map(|t| t.to_string()).collect();
        newest(current, &tags)
    }

    #[test]
    fn picks_the_highest_desk_release() {
        let tags = ["desk-v0.2.0-beta.2", "desk-v0.2.0-beta.10", "v9.0.0", "x"];
        assert_eq!(
            newest_of("0.2.0-beta.1", &tags).as_deref(),
            Some("0.2.0-beta.10")
        );
        assert_eq!(newest_of("0.2.0-beta.10", &tags), None);
        assert_eq!(newest_of("0.2.0", &tags), None);
    }

    #[test]
    fn stable_users_are_not_offered_a_beta() {
        let tags = ["desk-v0.3.0-beta.1", "desk-v0.2.1"];
        assert_eq!(newest_of("0.2.0", &tags).as_deref(), Some("0.2.1"));
        assert_eq!(
            newest_of("0.2.0-beta.1", &tags).as_deref(),
            Some("0.3.0-beta.1")
        );
    }

    #[test]
    fn page_accepts_only_a_version() {
        assert_eq!(
            page("0.2.0-beta.1").as_deref(),
            Some("https://github.com/aivance-kr/AINoto/releases/tag/desk-v0.2.0-beta.1")
        );
        assert_eq!(page("../../evil"), None);
    }
}
