//! 운영자 대시보드 껍데기 (이슈 #79). 게시판·회원 관리는 후속 이슈에서 채운다.

use crate::framework::core::{AppResult, Ctx};

pub async fn index(ctx: Ctx) -> AppResult {
    ctx.view("admin/index.html", minijinja::context! {})
}
