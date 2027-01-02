//! 글쓰기 저장본(이슈 #138) 삭제 신호. 저장본은 브라우저에만 있으므로 쿠키로 `confirm.js` 에 알린다.

use axum::http::{header, HeaderValue};
use axum::response::Response;

/// 저장에 성공한 글의 저장본을 지우게 한다. `confirm.js` 가 읽어야 하므로 HttpOnly 가 아니다
pub fn release(mut res: Response, key: &str) -> Response {
    let cookie = format!("ainoto_draft_done={key}; Path=/; Max-Age=600; SameSite=Lax");
    if let Ok(v) = HeaderValue::from_str(&cookie) {
        res.headers_mut().append(header::SET_COOKIE, v);
    }
    res
}

/// 로그아웃·탈퇴: 공용 PC 를 고려해 이 브라우저의 저장본을 모두 지우게 한다
pub fn release_all(res: Response) -> Response {
    release(res, "all")
}
