//! 소셜 로그인 OAuth 흐름: `state`·PKCE·토큰 교환·프로필 조회 (#145, spec 5.7).

use super::social_config::{redirect_uri, Provider, ProviderConfig};
use super::social_profile::{parse_profile, ProfileError, SocialProfile};
use oauth2::basic::{
    BasicErrorResponse, BasicRevocationErrorResponse, BasicTokenIntrospectionResponse,
    BasicTokenType,
};
use oauth2::{
    AccessToken, AuthType, AuthUrl, AuthorizationCode, Client, ClientId, ClientSecret, CsrfToken,
    PkceCodeChallenge, PkceCodeVerifier, RedirectUrl, RefreshToken, RequestTokenError, Scope,
    StandardRevocableToken, TokenResponse, TokenUrl,
};
use serde::{Deserialize, Serialize};
use std::fmt;
use std::time::Duration;

/// 흐름 유효 시간(초). 시작 후 10분이 지나면 콜백을 거부한다.
pub const FLOW_TTL_SECS: i64 = 600;
/// 흐름을 저장하는 세션 키.
pub const FLOW_SESSION_KEY: &str = "oauth_flow";
/// 토큰 교환·프로필 조회 HTTP 타임아웃.
const HTTP_TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FlowMode {
    Login,
    Link,
}

/// 세션(`oauth_flow`)에 JSON 으로 저장하는 1회용 흐름 상태.
#[derive(Clone, Serialize, Deserialize)]
pub struct Flow {
    pub provider: String,
    pub state: String,
    pub pkce_verifier: String,
    pub next: String,
    pub mode: FlowMode,
    /// 연동 모드를 시작한 회원 ID. 콜백 시점 회원과 같아야 연동한다(로그인 모드는 `None`).
    #[serde(default)]
    pub link_user_id: Option<i64>,
    pub expires_at: i64,
}

impl fmt::Debug for Flow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Flow")
            .field("provider", &self.provider)
            .field("state", &"***")
            .field("pkce_verifier", &"***")
            .field("next", &self.next)
            .field("mode", &self.mode)
            .field("link_user_id", &self.link_user_id)
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// 원인 상세(코드·토큰·응답 본문)는 담지 않는다.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchError {
    Network,
    Profile(ProfileError),
}

/// 토큰 응답 중 액세스 토큰만 쓴다. 네이버는 `expires_in` 을 문자열로 주므로
/// 표준 응답 타입 대신 필요한 필드만 읽는 관대한 타입을 쓴다(나머지 필드는 무시).
#[derive(Clone, Serialize, Deserialize)]
struct AccessOnlyTokenResponse {
    access_token: AccessToken,
    #[serde(default = "bearer")]
    token_type: BasicTokenType,
}

fn bearer() -> BasicTokenType {
    BasicTokenType::Bearer
}

impl fmt::Debug for AccessOnlyTokenResponse {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessOnlyTokenResponse(***)")
    }
}

impl TokenResponse for AccessOnlyTokenResponse {
    type TokenType = BasicTokenType;
    fn access_token(&self) -> &AccessToken {
        &self.access_token
    }
    fn token_type(&self) -> &BasicTokenType {
        &self.token_type
    }
    fn expires_in(&self) -> Option<Duration> {
        None
    }
    fn refresh_token(&self) -> Option<&RefreshToken> {
        None
    }
    fn scopes(&self) -> Option<&Vec<Scope>> {
        None
    }
}

type FlowClient = Client<
    BasicErrorResponse,
    AccessOnlyTokenResponse,
    BasicTokenIntrospectionResponse,
    StandardRevocableToken,
    BasicRevocationErrorResponse,
>;

fn base_client(p: Provider, cfg: &ProviderConfig) -> FlowClient {
    let client = FlowClient::new(ClientId::new(cfg.client_id.clone()));
    match RedirectUrl::new(redirect_uri(p)) {
        Ok(r) => client.set_redirect_uri(r),
        Err(_) => {
            // APP_BASE_URL 이 잘못된 경우. 패닉 대신 경고만 남기고 제공자가 거부하게 둔다.
            tracing::warn!(
                provider = p.slug(),
                "social redirect_uri invalid (check APP_BASE_URL)"
            );
            client
        }
    }
}

/// 인가 URL 과 세션에 저장할 흐름을 만든다(PKCE S256, `state` 난수).
/// `link_user_id` 는 연동 모드에서만 쓰며, 로그인 모드면 무시하고 `None` 으로 저장한다.
pub fn start(
    p: Provider,
    cfg: &ProviderConfig,
    next: String,
    mode: FlowMode,
    link_user_id: Option<i64>,
    now: i64,
) -> (String, Flow) {
    let auth_url = AuthUrl::new(cfg.auth_url.to_string()).expect("고정된 제공자 인가 URL");
    let client = base_client(p, cfg).set_auth_uri(auth_url);
    let (challenge, verifier) = PkceCodeChallenge::new_random_sha256();
    let (url, state) = client
        .authorize_url(CsrfToken::new_random)
        .add_scopes(cfg.scopes.iter().map(|s| Scope::new((*s).to_string())))
        .set_pkce_challenge(challenge)
        .url();
    let flow = Flow {
        provider: p.slug().to_string(),
        state: state.secret().clone(),
        pkce_verifier: verifier.secret().clone(),
        next,
        mode,
        link_user_id: match mode {
            FlowMode::Link => link_user_id,
            FlowMode::Login => None,
        },
        expires_at: now + FLOW_TTL_SECS,
    };
    (url.to_string(), flow)
}

/// 제공자 일치 · 만료 전 · `state` 일치(상수 시간 비교)일 때만 `true`.
pub fn validate_flow(flow: &Flow, provider: Provider, returned_state: &str, now: i64) -> bool {
    let state_ok = constant_time_eq(flow.state.as_bytes(), returned_state.as_bytes());
    let provider_ok = flow.provider == provider.slug();
    let fresh = now <= flow.expires_at;
    !flow.state.is_empty() && state_ok && provider_ok && fresh
}

/// 길이가 다르면 즉시 `false`(state 길이는 비밀이 아님), 같으면 모든 바이트를 끝까지 비교한다.
fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let diff = a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y));
    std::hint::black_box(diff) == 0
}

#[cfg(test)]
static FAKE_PROFILE: std::sync::Mutex<Option<Result<SocialProfile, FetchError>>> =
    std::sync::Mutex::new(None);

/// 테스트 전용: 설정하면 `fetch_profile` 이 네트워크 없이 이 값을 돌려준다(`None` 으로 해제).
/// 프로세스 전역 상태라 이 훅을 설정하는 테스트끼리는 직렬화해야 한다(예: `APP_LOCK` 쓰기 잠금)
/// 그리고 drop 가드 등으로 반드시 해제한다.
#[cfg(test)]
pub fn set_fake_profile(v: Option<Result<SocialProfile, FetchError>>) {
    *FAKE_PROFILE.lock().unwrap_or_else(|e| e.into_inner()) = v;
}

/// 인가 코드 → 토큰 교환(`oauth2`) → 프로필 GET(Bearer) → `parse_profile`.
/// 로그·오류에는 제공자 이름과 실패 분류만 남긴다(코드·토큰·응답 본문 금지).
pub async fn fetch_profile(
    p: Provider,
    cfg: &ProviderConfig,
    code: &str,
    flow: &Flow,
) -> Result<SocialProfile, FetchError> {
    #[cfg(test)]
    if let Some(v) = FAKE_PROFILE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
    {
        return v;
    }

    // 리디렉션을 따라가지 않는다(SSRF·토큰 유출 방지).
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(HTTP_TIMEOUT)
        .build()
        .map_err(|_| {
            tracing::warn!(provider = p.slug(), "social http client build failed");
            FetchError::Network
        })?;

    let token_url = TokenUrl::new(cfg.token_url.to_string()).expect("고정된 제공자 토큰 URL");
    // 세 제공자 모두 client_id/secret 을 POST 본문으로 받는다.
    let client = base_client(p, cfg)
        .set_client_secret(ClientSecret::new(cfg.client_secret.clone()))
        .set_auth_type(AuthType::RequestBody)
        .set_token_uri(token_url);
    let mut req = client
        .exchange_code(AuthorizationCode::new(code.to_string()))
        .set_pkce_verifier(PkceCodeVerifier::new(flow.pkce_verifier.clone()));
    if p == Provider::Naver {
        // 네이버 토큰 API 는 state 를 필수로 요구한다.
        req = req.add_extra_param("state", flow.state.clone());
    }
    let token = req.request_async(&http).await.map_err(|e| {
        let kind = match e {
            RequestTokenError::ServerResponse(_) => "server_response",
            RequestTokenError::Request(_) => "request",
            RequestTokenError::Parse(_, _) => "parse",
            RequestTokenError::Other(_) => "other",
        };
        tracing::warn!(provider = p.slug(), kind, "social token exchange failed");
        FetchError::Network
    })?;

    let resp = http
        .get(cfg.profile_url)
        .bearer_auth(token.access_token().secret())
        .send()
        .await
        .map_err(|_| {
            tracing::warn!(provider = p.slug(), "social profile request failed");
            FetchError::Network
        })?;
    if !resp.status().is_success() {
        tracing::warn!(
            provider = p.slug(),
            status = resp.status().as_u16(),
            "social profile non-success status"
        );
        return Err(FetchError::Network);
    }
    let body: serde_json::Value = resp.json().await.map_err(|_| {
        tracing::warn!(provider = p.slug(), "social profile body invalid");
        FetchError::Network
    })?;
    parse_profile(p, &body).map_err(|e| {
        tracing::warn!(provider = p.slug(), error = ?e, "social profile rejected");
        FetchError::Profile(e)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ProviderConfig {
        ProviderConfig {
            client_id: "test-client-id".into(),
            client_secret: "very-secret-value".into(),
            auth_url: "https://accounts.google.com/o/oauth2/v2/auth",
            token_url: "https://oauth2.googleapis.com/token",
            profile_url: "https://openidconnect.googleapis.com/v1/userinfo",
            scopes: &["openid", "email", "profile"],
        }
    }

    fn sample(now: i64) -> Flow {
        start(
            Provider::Google,
            &cfg(),
            "/board".into(),
            FlowMode::Login,
            Some(9),
            now,
        )
        .1
    }

    #[test]
    fn start_builds_url_with_state_and_pkce() {
        let (url, flow) = start(
            Provider::Google,
            &cfg(),
            "/me".into(),
            FlowMode::Link,
            Some(42),
            1_000,
        );
        assert!(url.starts_with("https://accounts.google.com/o/oauth2/v2/auth?"));
        assert!(url.contains("state="));
        assert!(url.contains("code_challenge="));
        assert!(url.contains("code_challenge_method=S256"));
        assert!(url.contains("redirect_uri="));
        assert!(url.contains("client_id=test-client-id"));
        assert!(url.contains("scope=openid+email+profile"));
        assert!(!url.contains("client_secret"));
        assert!(!url.contains("very-secret-value"));
        assert!(url.contains(&format!("state={}", flow.state)));
        assert!(
            !url.contains(&flow.pkce_verifier),
            "verifier 는 URL 에 없어야 함"
        );
        assert_eq!(flow.provider, "google");
        assert_eq!(flow.next, "/me");
        assert_eq!(flow.mode, FlowMode::Link);
        assert_eq!(flow.link_user_id, Some(42));
        // 로그인 모드는 회원 ID 를 받아도 저장하지 않는다
        assert_eq!(sample(1_000).link_user_id, None);
        assert_eq!(flow.expires_at, 1_000 + FLOW_TTL_SECS);
        assert!(flow.state.len() >= 16);
        assert!(flow.pkce_verifier.len() >= 43);
        // 매번 새 난수
        let other = sample(1_000);
        assert_ne!(flow.state, other.state);
        assert_ne!(flow.pkce_verifier, other.pkce_verifier);
        // 세션 저장용 JSON 왕복
        let json = serde_json::to_string(&flow).unwrap();
        assert!(json.contains("\"mode\":\"link\""));
        let back: Flow = serde_json::from_str(&json).unwrap();
        assert_eq!(back.state, flow.state);
        assert_eq!(back.link_user_id, Some(42));
        // 필드가 없던 이전 형식도 읽힌다
        let legacy = json.replace(",\"link_user_id\":42", "");
        assert_ne!(legacy, json);
        let old: Flow = serde_json::from_str(&legacy).unwrap();
        assert_eq!(old.link_user_id, None);
    }

    #[test]
    fn validate_flow_accepts_matching() {
        let f = sample(1_000);
        assert!(validate_flow(
            &f,
            Provider::Google,
            &f.state.clone(),
            1_000 + FLOW_TTL_SECS
        ));
    }

    #[test]
    fn validate_flow_rejects_wrong_state() {
        let f = sample(1_000);
        assert!(!validate_flow(&f, Provider::Google, "wrong", 1_001));
        assert!(!validate_flow(&f, Provider::Google, "", 1_001));
        let mut tampered = f.state.clone();
        tampered.push('x');
        assert!(!validate_flow(&f, Provider::Google, &tampered, 1_001));
    }

    #[test]
    fn validate_flow_rejects_same_length_one_byte_flip() {
        let f = sample(1_000);
        let mut flipped = f.state.clone();
        let last = flipped.pop().unwrap();
        flipped.push(if last == 'A' { 'B' } else { 'A' });
        assert_eq!(flipped.len(), f.state.len());
        assert!(!validate_flow(&f, Provider::Google, &flipped, 1_001));
    }

    #[test]
    fn validate_flow_rejects_empty_state() {
        let mut f = sample(1_000);
        f.state = String::new();
        assert!(!validate_flow(&f, Provider::Google, "", 1_001));
    }

    #[test]
    fn validate_flow_rejects_expired() {
        let f = sample(1_000);
        assert!(!validate_flow(
            &f,
            Provider::Google,
            &f.state.clone(),
            1_000 + FLOW_TTL_SECS + 1
        ));
    }

    #[test]
    fn validate_flow_rejects_other_provider() {
        let f = sample(1_000);
        assert!(!validate_flow(&f, Provider::Kakao, &f.state.clone(), 1_001));
    }

    #[test]
    fn flow_debug_hides_state() {
        let f = sample(1_000);
        let dbg = format!("{f:?}");
        assert!(!dbg.contains(&f.state));
        assert!(!dbg.contains(&f.pkce_verifier));
        assert!(dbg.contains("***"));
        assert!(dbg.contains("google"));
    }

    #[test]
    fn token_response_accepts_naver_string_expires_in() {
        let body = r#"{"access_token":"AT-secret","refresh_token":"RT","token_type":"bearer","expires_in":"3600"}"#;
        let t: AccessOnlyTokenResponse = serde_json::from_str(body).unwrap();
        assert_eq!(t.access_token().secret(), "AT-secret");
        assert!(!format!("{t:?}").contains("AT-secret"));
        let g = r#"{"access_token":"x","expires_in":3599,"scope":"openid","token_type":"Bearer","id_token":"y"}"#;
        assert!(serde_json::from_str::<AccessOnlyTokenResponse>(g).is_ok());
        let err = r#"{"error":"invalid_request","error_description":"no"}"#;
        assert!(serde_json::from_str::<AccessOnlyTokenResponse>(err).is_err());
    }

    #[tokio::test]
    async fn fetch_profile_uses_fake_without_network() {
        let fake = SocialProfile {
            provider_user_id: "u1".into(),
            email: "a@example.com".into(),
            nickname: "닉네임".into(),
        };
        // 패닉해도 전역 훅이 남지 않도록 drop 시 해제한다.
        struct ClearFake;
        impl Drop for ClearFake {
            fn drop(&mut self) {
                set_fake_profile(None);
            }
        }
        let _guard = ClearFake;
        set_fake_profile(Some(Ok(fake.clone())));
        let f = sample(1_000);
        let got = fetch_profile(Provider::Google, &cfg(), "code", &f).await;
        assert_eq!(got, Ok(fake));
    }
}
