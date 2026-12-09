//! 열람자(Viewer) 판정 (TRD §4). 세션의 `user_id` 로 DB 를 조회해 결정한다.

use crate::framework::core::Ctx;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Viewer {
    Guest,
    Member(i64),
    Admin(i64),
}

impl Viewer {
    /// Guest 0 < Member 1 < Admin 2 (게시판 권한 비교용, 후속 이슈에서 사용)
    #[allow(dead_code)]
    pub fn rank(&self) -> u8 {
        match self {
            Viewer::Guest => 0,
            Viewer::Member(_) => 1,
            Viewer::Admin(_) => 2,
        }
    }
}

/// DB 행(role, status)으로 Viewer 를 정한다. `active` 가 아니면(탈퇴·미인증) Guest.
pub fn viewer_from_row(id: i64, role: &str, status: &str) -> Viewer {
    match (status, role) {
        ("active", "admin") => Viewer::Admin(id),
        ("active", "member") => Viewer::Member(id),
        _ => Viewer::Guest,
    }
}

/// 현재 요청의 Viewer. 세션이 없거나 계정이 없거나 탈퇴 상태면 Guest.
pub async fn viewer(ctx: &Ctx) -> Viewer {
    let Some(uid) = ctx.session.get::<i64>("user_id").await else {
        return Viewer::Guest;
    };
    match sqlx::query_as::<_, (String, String)>("SELECT role, status FROM users WHERE id = ?")
        .bind(uid)
        .fetch_optional(&ctx.db)
        .await
    {
        Ok(Some((role, status))) => viewer_from_row(uid, &role, &status),
        Ok(None) => Viewer::Guest,
        Err(e) => {
            tracing::error!(error = %e, "viewer 조회 실패 → Guest");
            Viewer::Guest
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn viewer_from_row_maps_role_and_status() {
        assert_eq!(viewer_from_row(1, "member", "active"), Viewer::Member(1));
        assert_eq!(viewer_from_row(2, "admin", "active"), Viewer::Admin(2));
        assert_eq!(viewer_from_row(3, "member", "withdrawn"), Viewer::Guest);
        assert_eq!(viewer_from_row(4, "admin", "withdrawn"), Viewer::Guest);
        assert_eq!(viewer_from_row(5, "member", "pending"), Viewer::Guest);
        assert!(Viewer::Admin(1).rank() > Viewer::Member(1).rank());
        assert!(Viewer::Member(1).rank() > Viewer::Guest.rank());
    }
}
