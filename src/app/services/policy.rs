//! 열람자(Viewer) 판정 (TRD §4). 세션의 `user_id` 로 DB 를 조회해 결정한다.

use crate::app::models::{board::Board, chat::ChatRoom, post::Post};
use crate::app::services::auth::{login_url, safe_next};
use crate::app::services::session_auth::{self, Slot};
use crate::framework::core::{AppError, Ctx};
use axum::{http::StatusCode, response::IntoResponse};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Viewer {
    Guest,
    Member(i64),
    Admin(i64),
}

impl Viewer {
    /// Guest 0 < Member 1 < Admin 2 (게시판 권한 비교용, 후속 이슈에서 사용)
    pub fn rank(&self) -> u8 {
        match self {
            Viewer::Guest => 0,
            Viewer::Member(_) => 1,
            Viewer::Admin(_) => 2,
        }
    }
}

/// 게시판 권한 값 → 등급. `all`=0 < `member`=1 < `admin`=2. 알 수 없는 값은 `None`.
fn perm_rank(perm: &str) -> Option<u8> {
    match perm {
        "all" => Some(0),
        "member" => Some(1),
        "admin" => Some(2),
        _ => None,
    }
}

/// 알 수 없는 권한 값은 누구에게도 허용하지 않는다(fail-closed).
fn allowed(viewer: Viewer, perm: &str) -> bool {
    perm_rank(perm).is_some_and(|need| viewer.rank() >= need)
}

// 컨트롤러(후속 이슈)에서 사용한다. 모든 권한 판정은 아래 함수로만 한다(인라인 비교 금지).
#[allow(dead_code)]
pub fn can_list(board: &Board, viewer: Viewer) -> bool {
    allowed(viewer, &board.perm_list)
}

#[allow(dead_code)]
pub fn can_read(board: &Board, viewer: Viewer) -> bool {
    allowed(viewer, &board.perm_read)
}

#[allow(dead_code)]
pub fn can_write(board: &Board, viewer: Viewer) -> bool {
    allowed(viewer, &board.perm_write)
}

#[allow(dead_code)]
pub fn can_comment(board: &Board, viewer: Viewer) -> bool {
    allowed(viewer, &board.perm_comment)
}

/// 글 수정·삭제: 운영자 또는 작성자 본인.
#[allow(dead_code)]
pub fn can_edit(post: &Post, viewer: Viewer) -> bool {
    match viewer {
        Viewer::Guest => false,
        Viewer::Admin(_) => true,
        Viewer::Member(id) => post.user_id == id,
    }
}

/// 비밀글 열람 규칙. 비밀글은 운영자 또는 작성자 본인만 본다.
pub fn can_read_secret(is_secret: bool, author_id: i64, viewer: Viewer) -> bool {
    if !is_secret {
        return true;
    }
    match viewer {
        Viewer::Admin(_) => true,
        Viewer::Member(id) => author_id == id,
        Viewer::Guest => false,
    }
}

/// 글 단위 열람 판정. 게시판 `can_read` 를 통과한 뒤에 추가로 확인한다.
pub fn can_read_post(post: &Post, viewer: Viewer) -> bool {
    can_read_secret(post.is_secret, post.user_id, viewer)
}

/// 댓글 삭제: 운영자 또는 댓글 작성자 본인.
pub fn can_delete_comment(comment_user_id: i64, viewer: Viewer) -> bool {
    match viewer {
        Viewer::Guest => false,
        Viewer::Admin(_) => true,
        Viewer::Member(id) => comment_user_id == id,
    }
}

/// 채팅방 입장(읽기·쓰기 공통). 활성 방이고 등급이 맞아야 한다.
/// 방 권한은 `member`|`admin` 뿐이라 비회원은 들어갈 수 없다(`all` 등 다른 값은 모두에게 닫는다).
pub fn can_enter_chat(room: &ChatRoom, viewer: Viewer) -> bool {
    room.is_active && is_valid_write_perm(&room.perm) && allowed(viewer, &room.perm)
}

/// 채팅 메시지 삭제: 운영자 또는 보낸 사람. 방 입장 권한(`can_enter_chat`)을 확인한 뒤에 쓴다.
pub fn can_delete_chat_message(author_id: i64, viewer: Viewer) -> bool {
    can_delete_comment(author_id, viewer)
}

/// `perm_list`/`perm_read` 로 저장 가능한 값(`all|member|admin`).
#[allow(dead_code)]
pub fn is_valid_read_perm(perm: &str) -> bool {
    perm_rank(perm).is_some()
}

/// `perm_write`/`perm_comment` 로 저장 가능한 값. 작성자 `user_id` 가 필요하므로 `all` 은 불가.
#[allow(dead_code)]
pub fn is_valid_write_perm(perm: &str) -> bool {
    matches!(perm, "member" | "admin")
}

/// 권한 부족 시 응답. 비회원 → `/login?next=<현재 경로>` 리다이렉트, 회원 등급 부족 → 403.
/// `next` 가 안전하지 않으면(`safe_next` 거부) `/login` 으로 보낸다.
#[allow(dead_code)]
pub fn denied(viewer: Viewer, current: &str) -> AppError {
    if viewer == Viewer::Guest {
        let target = safe_next(current).map_or_else(|| "/login".to_string(), |n| login_url(&n));
        return AppError::Response(axum::response::Redirect::to(&target).into_response());
    }
    AppError::Status(StatusCode::FORBIDDEN, "접근 권한이 없습니다.".into())
}

/// DB 행(role, status)으로 Viewer 를 정한다. `active` 가 아니면(탈퇴·미인증) Guest.
pub fn viewer_from_row(id: i64, role: &str, status: &str) -> Viewer {
    match (status, role) {
        ("active", "admin") => Viewer::Admin(id),
        ("active", "member") => Viewer::Member(id),
        _ => Viewer::Guest,
    }
}

/// 현재 요청의 Viewer. 세션이 없거나 무효(비밀번호 변경 포함)이거나 계정이 없거나 탈퇴 상태면 Guest.
pub async fn viewer(ctx: &Ctx) -> Viewer {
    session_auth::check_or_guest(&ctx.db, &ctx.session, Slot::User).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;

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

    fn board(list: &str, read: &str, write: &str, comment: &str) -> Board {
        let now = chrono::Utc::now();
        Board {
            id: 1,
            slug: "free".into(),
            name: "자유".into(),
            description: None,
            skin: "list".into(),
            per_page: 20,
            perm_list: list.into(),
            perm_read: read.into(),
            perm_write: write.into(),
            perm_comment: comment.into(),
            created_at: now,
            updated_at: now,
        }
    }

    fn post(user_id: i64) -> Post {
        let now = chrono::Utc::now();
        Post {
            id: 1,
            board_id: 1,
            user_id,
            title: "t".into(),
            content: String::new(),
            summary: String::new(),
            meta_description: None,
            thumbnail_file_id: None,
            view_count: 0,
            comment_count: 0,
            like_count: 0,
            is_notice: false,
            is_secret: false,
            created_at: now,
            updated_at: now,
            published_at: None,
            deleted_at: None,
        }
    }

    const VIEWERS: [Viewer; 3] = [Viewer::Guest, Viewer::Member(1), Viewer::Admin(9)];

    /// 채팅방 권한 × 활성 여부 × 열람자. 비회원은 어떤 값이어도 못 들어간다(이슈 #39).
    #[test]
    fn chat_room_permission_table() {
        let now = chrono::Utc::now();
        let table = [
            ("member", true, [false, true, true]),
            ("admin", true, [false, false, true]),
            ("member", false, [false, false, false]),
            ("admin", false, [false, false, false]),
            // 저장할 수 없는 값이 들어 있으면 누구에게도 열지 않는다
            ("all", true, [false, false, false]),
            ("owner", true, [false, false, false]),
        ];
        for (perm, is_active, want) in table {
            let room = ChatRoom {
                id: 1,
                slug: "lobby".into(),
                name: "로비".into(),
                description: None,
                perm: perm.into(),
                sort_order: 0,
                is_active,
                created_at: now,
                updated_at: now,
            };
            for (viewer, ok) in VIEWERS.into_iter().zip(want) {
                assert_eq!(
                    can_enter_chat(&room, viewer),
                    ok,
                    "{perm} active={is_active} {viewer:?}"
                );
            }
        }
    }

    /// 게시판 권한(all/member/admin) × 열람자(비회원/회원/운영자) 조합 표
    #[test]
    fn board_permission_table() {
        // (권한값, [비회원, 회원, 운영자] 허용 여부)
        let table = [
            ("all", [true, true, true]),
            ("member", [false, true, true]),
            ("admin", [false, false, true]),
        ];
        for (perm, expect) in table {
            let b = board(perm, perm, perm, perm);
            for (v, want) in VIEWERS.iter().zip(expect) {
                assert_eq!(can_list(&b, *v), want, "list {perm} {v:?}");
                assert_eq!(can_read(&b, *v), want, "read {perm} {v:?}");
                assert_eq!(can_write(&b, *v), want, "write {perm} {v:?}");
                assert_eq!(can_comment(&b, *v), want, "comment {perm} {v:?}");
            }
        }
    }

    #[test]
    fn each_action_uses_its_own_permission() {
        let b = board("all", "member", "admin", "member");
        assert!(can_list(&b, Viewer::Guest));
        assert!(!can_read(&b, Viewer::Guest));
        assert!(can_read(&b, Viewer::Member(1)));
        assert!(!can_write(&b, Viewer::Member(1)));
        assert!(can_write(&b, Viewer::Admin(9)));
        assert!(can_comment(&b, Viewer::Member(1)));
        assert!(!can_comment(&b, Viewer::Guest));
    }

    #[test]
    fn unknown_permission_value_denies_everyone() {
        let b = board("bogus", "", "ALL", "Member");
        for v in VIEWERS {
            assert!(!can_list(&b, v));
            assert!(!can_read(&b, v));
            assert!(!can_write(&b, v));
            assert!(!can_comment(&b, v));
        }
    }

    #[test]
    fn can_edit_is_author_or_admin() {
        let p = post(1);
        assert!(!can_edit(&p, Viewer::Guest));
        assert!(can_edit(&p, Viewer::Member(1)));
        assert!(!can_edit(&p, Viewer::Member(2)));
        assert!(can_edit(&p, Viewer::Admin(9)));
        // 작성자 id 0 과 비회원이 우연히 같아 보여도 비회원은 불가
        assert!(!can_edit(&post(0), Viewer::Guest));
    }

    #[test]
    fn secret_post_is_readable_by_author_or_admin_only() {
        let mut p = post(1);
        for v in VIEWERS {
            assert!(can_read_post(&p, v), "일반글 {v:?}");
        }
        p.is_secret = true;
        assert!(!can_read_post(&p, Viewer::Guest));
        assert!(can_read_post(&p, Viewer::Member(1)));
        assert!(!can_read_post(&p, Viewer::Member(2)));
        assert!(can_read_post(&p, Viewer::Admin(9)));
        p.user_id = 0;
        assert!(!can_read_post(&p, Viewer::Guest));
    }

    #[test]
    fn write_and_comment_perm_reject_all() {
        assert!(is_valid_write_perm("member"));
        assert!(is_valid_write_perm("admin"));
        assert!(!is_valid_write_perm("all"));
        assert!(!is_valid_write_perm(""));
        assert!(!is_valid_write_perm("Member"));
        assert!(is_valid_read_perm("all"));
        assert!(!is_valid_read_perm("nobody"));
    }

    #[test]
    fn denial_guest_goes_to_login_with_next_member_gets_403() {
        let r = denied(Viewer::Guest, "/b/free/12?page=2").into_response();
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
        assert_eq!(
            r.headers().get("location").unwrap(),
            "/login?next=%2Fb%2Ffree%2F12%3Fpage%3D2"
        );
        for v in [Viewer::Member(1), Viewer::Admin(9)] {
            assert_eq!(
                denied(v, "/b/x").into_response().status(),
                StatusCode::FORBIDDEN
            );
        }
    }

    #[test]
    fn denial_guest_with_unsafe_next_goes_to_plain_login() {
        let r = denied(Viewer::Guest, "//evil.com").into_response();
        assert_eq!(r.headers().get("location").unwrap(), "/login");
    }
}
