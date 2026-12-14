//! 소셜 로그인 제공자 설정(환경변수 기반, #145).

use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Google,
    Naver,
    Kakao,
}

impl Provider {
    pub fn parse(s: &str) -> Option<Provider> {
        match s {
            "google" => Some(Provider::Google),
            "naver" => Some(Provider::Naver),
            "kakao" => Some(Provider::Kakao),
            _ => None,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Provider::Google => "google",
            Provider::Naver => "naver",
            Provider::Kakao => "kakao",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Provider::Google => "Google",
            Provider::Naver => "네이버",
            Provider::Kakao => "카카오",
        }
    }

    pub fn all() -> [Provider; 3] {
        [Provider::Google, Provider::Naver, Provider::Kakao]
    }
}

#[derive(Clone)]
pub struct ProviderConfig {
    pub client_id: String,
    pub client_secret: String,
    pub auth_url: &'static str,
    pub token_url: &'static str,
    pub profile_url: &'static str,
    pub scopes: &'static [&'static str],
}

impl fmt::Debug for ProviderConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProviderConfig")
            .field("client_id", &self.client_id)
            .field("client_secret", &"***")
            .field("auth_url", &self.auth_url)
            .field("token_url", &self.token_url)
            .field("profile_url", &self.profile_url)
            .field("scopes", &self.scopes)
            .finish()
    }
}

fn env_prefix(p: Provider) -> &'static str {
    match p {
        Provider::Google => "SOCIAL_GOOGLE",
        Provider::Naver => "SOCIAL_NAVER",
        Provider::Kakao => "SOCIAL_KAKAO",
    }
}

/// id·secret 이 모두 비어 있지 않을 때만 `Some`.
pub fn config(p: Provider) -> Option<ProviderConfig> {
    let prefix = env_prefix(p);
    let client_id = std::env::var(format!("{prefix}_CLIENT_ID")).unwrap_or_default();
    let client_secret = std::env::var(format!("{prefix}_CLIENT_SECRET")).unwrap_or_default();
    let (client_id, client_secret) = (
        client_id.trim().to_string(),
        client_secret.trim().to_string(),
    );
    if client_id.is_empty() || client_secret.is_empty() {
        return None;
    }
    let (auth_url, token_url, profile_url, scopes): (_, _, _, &'static [&'static str]) = match p {
        Provider::Google => (
            "https://accounts.google.com/o/oauth2/v2/auth",
            "https://oauth2.googleapis.com/token",
            "https://openidconnect.googleapis.com/v1/userinfo",
            &["openid", "email", "profile"],
        ),
        Provider::Naver => (
            "https://nid.naver.com/oauth2.0/authorize",
            "https://nid.naver.com/oauth2.0/token",
            "https://openapi.naver.com/v1/nid/me",
            &[],
        ),
        Provider::Kakao => (
            "https://kauth.kakao.com/oauth/authorize",
            "https://kauth.kakao.com/oauth/token",
            "https://kapi.kakao.com/v2/user/me",
            &["account_email", "profile_nickname"],
        ),
    };
    Some(ProviderConfig {
        client_id,
        client_secret,
        auth_url,
        token_url,
        profile_url,
        scopes,
    })
}

pub fn enabled_providers() -> Vec<Provider> {
    Provider::all()
        .into_iter()
        .filter(|p| config(*p).is_some())
        .collect()
}

pub fn redirect_uri(p: Provider) -> String {
    format!(
        "{}/auth/{}/callback",
        crate::app::services::seo::site_base_url(),
        p.slug()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_known_and_unknown() {
        assert_eq!(Provider::parse("google"), Some(Provider::Google));
        assert_eq!(Provider::parse("github"), None);
        assert_eq!(Provider::Naver.label(), "네이버");
    }

    // 환경변수는 프로세스 전역이라 한 테스트에서 순차 검증한다.
    #[test]
    fn config_env_behaviour() {
        std::env::remove_var("SOCIAL_KAKAO_CLIENT_ID");
        std::env::remove_var("SOCIAL_KAKAO_CLIENT_SECRET");
        assert!(config(Provider::Kakao).is_none());
        assert!(!enabled_providers().contains(&Provider::Kakao));

        std::env::set_var("SOCIAL_KAKAO_CLIENT_ID", "kid");
        assert!(config(Provider::Kakao).is_none(), "secret 없으면 None");

        std::env::set_var("SOCIAL_KAKAO_CLIENT_SECRET", "super-secret-value");
        let c = config(Provider::Kakao).expect("both set");
        assert_eq!(c.client_id, "kid");
        assert_eq!(c.scopes, &["account_email", "profile_nickname"]);
        assert!(enabled_providers().contains(&Provider::Kakao));

        let dbg = format!("{c:?}");
        assert!(!dbg.contains("super-secret-value"));
        assert!(dbg.contains("***"));

        assert!(redirect_uri(Provider::Kakao).ends_with("/auth/kakao/callback"));

        std::env::remove_var("SOCIAL_KAKAO_CLIENT_ID");
        std::env::remove_var("SOCIAL_KAKAO_CLIENT_SECRET");
    }
}
