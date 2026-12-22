//! 채팅 연결 허브(이슈 #40). 접속 목록·입장권·방별 순서 잠금·전송 제한을 메모리에서만 관리한다.
//!
//! 단일 프로세스 전제다. 전역 static 이 아니라 `Arc<ChatHub>` 를 ws 핸들러와 컨트롤러가 나눠 갖는다.
//! 내부 잠금은 `await` 를 걸치지 않고, 전파는 `try_send` 라서 느린 연결이 방을 막지 못한다.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::sync::{mpsc, watch};

use crate::app::models::chat::ChatRoom;
use crate::app::services::email_verification::{generate_token, hash_token};

/// 한 사람이 동시에 들고 있을 수 있는 입장권 수. 넘으면 오래된 것부터 버린다.
const TICKETS_PER_USER: usize = 10;
/// 전송 제한: 이 시간 안에
const RATE_WINDOW: Duration = Duration::from_secs(10);
/// 이만큼까지 받고
const RATE_MAX: usize = 8;
/// 넘으면 이만큼 거절한다.
const RATE_PENALTY: Duration = Duration::from_secs(10);
/// 같은 내용 연속 전송을 막는 시간
const REPEAT_WINDOW: Duration = Duration::from_secs(60);

/// 허브 한도. 테스트에서 작은 값으로 바꿀 수 있게 묶어 둔다.
#[derive(Clone, Debug)]
pub struct Limits {
    pub total: usize,
    pub per_room: usize,
    pub per_user: usize,
    /// 연결별 전송 대기열 길이
    pub queue: usize,
    pub ping: Duration,
    pub pong: Duration,
    pub auth: Duration,
    pub lifetime: Duration,
    pub ticket_ttl: Duration,
    /// 접속자 변경을 모아 보내는 간격
    pub presence_delay: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            total: 1_000,
            per_room: 500,
            per_user: 5,
            queue: 100,
            ping: Duration::from_secs(30),
            pong: Duration::from_secs(75),
            auth: Duration::from_secs(5),
            lifetime: Duration::from_secs(2 * 60 * 60),
            ticket_ttl: Duration::from_secs(30),
            presence_delay: Duration::from_millis(500),
        }
    }
}

/// 서버가 연결을 끊는 이유. `error` 는 프로토콜 오류 코드, `key` 는 안내 문구의 번역 키.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Close {
    pub code: u16,
    pub error: &'static str,
    pub key: &'static str,
}

impl Close {
    const fn new(code: u16, error: &'static str, key: &'static str) -> Self {
        Self { code, error, key }
    }
    pub const AUTH: Self = Self::new(4401, "auth_failed", "chat.ws.auth_failed");
    pub const FORBIDDEN: Self = Self::new(4403, "forbidden", "chat.ws.forbidden");
    pub const BANNED: Self = Self::new(4403, "banned", "chat.ws.banned");
    pub const CLOSED: Self = Self::new(4404, "room_closed", "chat.ws.room_closed");
    pub const FULL: Self = Self::new(4429, "rate_limited", "chat.ws.full");
    pub const BAD_FRAME: Self = Self::new(4400, "server_error", "chat.ws.bad_frame");
    pub const TOO_BIG: Self = Self::new(1009, "too_long", "chat.ws.too_big");
    /// 대기열이 찼거나 최대 유지 시간이 지났다. 다시 붙으면 빠진 메시지를 받는다.
    pub const RECONNECT: Self = Self::new(4408, "server_error", "chat.ws.reconnect");
    pub const SERVER: Self = Self::new(1011, "server_error", "chat.ws.server_error");
}

/// 입장권에 묶인 정보
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ticket {
    pub user_id: i64,
    /// 발급 때 세션의 비밀번호 지문
    pub stamp: String,
    pub room_id: i64,
    pub rank: u8,
    /// 운영자 활동 기록에 남길 접속 주소 해시
    pub ip_hash: String,
}

struct StoredTicket {
    ticket: Ticket,
    issued: Instant,
}

/// 접속자 한 명(탭이 여러 개여도 하나)
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Person {
    pub user_id: i64,
    pub nickname: String,
}

struct Conn {
    person: Person,
    queue: mpsc::Sender<Arc<str>>,
    kill: watch::Sender<Option<Close>>,
}

impl Conn {
    /// 먼저 정해진 이유가 이긴다.
    fn kill(&self, close: Close) {
        self.kill.send_if_modified(|slot| {
            let first = slot.is_none();
            if first {
                *slot = Some(close);
            }
            first
        });
    }
}

#[derive(Default)]
struct SendLog {
    recent: VecDeque<Instant>,
    blocked_until: Option<Instant>,
}

impl SendLog {
    fn is_idle(&self, now: Instant) -> bool {
        self.blocked_until.is_none_or(|t| t <= now)
            && self
                .recent
                .back()
                .is_none_or(|t| now.duration_since(*t) >= RATE_WINDOW)
    }
}

#[derive(Default)]
struct Inner {
    /// 키는 입장권 원문이 아니라 SHA-256 해시
    tickets: HashMap<String, StoredTicket>,
    rooms: HashMap<i64, HashMap<u64, Conn>>,
    next_id: u64,
    order: HashMap<i64, Arc<tokio::sync::Mutex<()>>>,
    sends: HashMap<i64, SendLog>,
    /// (회원, 방) → 마지막으로 저장한 내용의 해시
    last: HashMap<(i64, i64), (String, Instant)>,
    presence_pending: HashSet<i64>,
}

pub struct ChatHub {
    pub limits: Limits,
    inner: Mutex<Inner>,
}

/// 방에 들어온 연결. 버리면 접속 목록에서 빠진다.
pub struct Joined {
    hub: Arc<ChatHub>,
    room_id: i64,
    id: u64,
    queue: mpsc::Sender<Arc<str>>,
    pub kill: watch::Receiver<Option<Close>>,
}

impl Joined {
    /// 이 연결에만 보낸다. 대기열이 차면 이 연결을 끊는다.
    pub fn send(&self, text: impl Into<Arc<str>>) {
        if self.queue.try_send(text.into()).is_err() {
            self.close(Close::RECONNECT);
        }
    }

    /// 끊기로 정해졌는가
    pub fn is_closed(&self) -> bool {
        self.kill.borrow().is_some()
    }

    pub fn close(&self, close: Close) {
        self.hub.remove(self.room_id, self.id, Some(close));
    }
}

impl Drop for Joined {
    fn drop(&mut self) {
        self.hub.remove(self.room_id, self.id, None);
    }
}

fn people(room: &HashMap<u64, Conn>) -> Vec<Person> {
    let mut conns: Vec<_> = room.iter().collect();
    conns.sort_by_key(|(id, _)| **id);
    let mut seen = HashSet::new();
    conns
        .into_iter()
        .filter(|(_, c)| seen.insert(c.person.user_id))
        .map(|(_, c)| c.person.clone())
        .collect()
}

impl ChatHub {
    pub fn new(limits: Limits) -> Arc<Self> {
        Arc::new(Self {
            limits,
            inner: Mutex::default(),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    // ── 입장권 ──

    /// 1회용 입장권을 만든다. 돌려준 원문은 어디에도 남기지 않는다.
    pub fn issue_ticket(&self, ticket: Ticket) -> String {
        self.issue_ticket_at(ticket, Instant::now())
    }

    fn issue_ticket_at(&self, ticket: Ticket, now: Instant) -> String {
        let token = generate_token();
        let user_id = ticket.user_id;
        let mut inner = self.lock();
        let ttl = self.limits.ticket_ttl;
        inner
            .tickets
            .retain(|_, t| now.duration_since(t.issued) < ttl);
        let mut mine: Vec<(Instant, String)> = inner
            .tickets
            .iter()
            .filter(|(_, t)| t.ticket.user_id == user_id)
            .map(|(hash, t)| (t.issued, hash.clone()))
            .collect();
        if mine.len() >= TICKETS_PER_USER {
            mine.sort();
            for (_, hash) in &mine[..=mine.len() - TICKETS_PER_USER] {
                inner.tickets.remove(hash);
            }
        }
        let stored = StoredTicket {
            ticket,
            issued: now,
        };
        inner.tickets.insert(hash_token(&token), stored);
        token
    }

    /// 입장권을 쓴다. 들어갈 방은 요청이 아니라 입장권에 묶인 값으로만 정해진다.
    pub fn take_ticket(&self, token: &str) -> Option<Ticket> {
        self.take_ticket_at(token, Instant::now())
    }

    fn take_ticket_at(&self, token: &str, now: Instant) -> Option<Ticket> {
        let stored = self.lock().tickets.remove(&hash_token(token))?;
        let alive = now.duration_since(stored.issued) < self.limits.ticket_ttl;
        alive.then_some(stored.ticket)
    }

    // ── 연결 ──

    /// 방에 넣는다. 한도를 넘으면 `None`.
    /// `first` 는 지금 접속자로 첫 프레임을 만든다. 다른 전파보다 반드시 먼저 대기열에 들어간다.
    pub fn join(
        self: &Arc<Self>,
        room_id: i64,
        person: Person,
        first: impl FnOnce(&[Person]) -> String,
    ) -> Option<(Joined, mpsc::Receiver<Arc<str>>)> {
        let mut inner = self.lock();
        let total: usize = inner.rooms.values().map(HashMap::len).sum();
        let in_room = inner.rooms.get(&room_id).map_or(0, HashMap::len);
        let mine = inner
            .rooms
            .values()
            .flat_map(HashMap::values)
            .filter(|c| c.person.user_id == person.user_id)
            .count();
        let l = &self.limits;
        if total >= l.total || in_room >= l.per_room || mine >= l.per_user {
            return None;
        }
        inner.next_id += 1;
        let id = inner.next_id;
        let (queue, outbox) = mpsc::channel(l.queue);
        let (kill_tx, kill) = watch::channel(None);
        let conn = Conn {
            person,
            queue: queue.clone(),
            kill: kill_tx,
        };
        let room = inner.rooms.entry(room_id).or_default();
        room.insert(id, conn);
        let _ = queue.try_send(first(&people(room)).into());
        drop(inner);
        self.presence_changed(room_id);
        let joined = Joined {
            hub: Arc::clone(self),
            room_id,
            id,
            queue,
            kill,
        };
        Some((joined, outbox))
    }

    fn remove(self: &Arc<Self>, room_id: i64, id: u64, close: Option<Close>) {
        let removed = {
            let mut inner = self.lock();
            let Some(room) = inner.rooms.get_mut(&room_id) else {
                return;
            };
            let conn = room.remove(&id);
            if room.is_empty() {
                inner.rooms.remove(&room_id);
            }
            conn
        };
        if let Some(conn) = removed {
            if let Some(close) = close {
                conn.kill(close);
            }
            self.presence_changed(room_id);
        }
    }

    /// 방 전체에 보낸다. 대기열이 찬 연결만 끊고 나머지는 그대로 받는다.
    pub fn broadcast(self: &Arc<Self>, room_id: i64, text: impl Into<Arc<str>>) {
        let text = text.into();
        let mut dropped = false;
        {
            let mut inner = self.lock();
            let Some(room) = inner.rooms.get_mut(&room_id) else {
                return;
            };
            room.retain(|_, conn| {
                let sent = conn.queue.try_send(Arc::clone(&text)).is_ok();
                if !sent {
                    conn.kill(Close::RECONNECT);
                    dropped = true;
                }
                sent
            });
            if room.is_empty() {
                inner.rooms.remove(&room_id);
            }
        }
        if dropped {
            self.presence_changed(room_id);
        }
    }

    // ── 강제 종료 ──

    /// 회원의 연결을 모두 끊고 입장권도 없앤다. `room_id` 를 주면 그 방만.
    pub fn kick_user(self: &Arc<Self>, user_id: i64, room_id: Option<i64>, close: Close) {
        self.kick(close, |room, user| {
            user == user_id && room_id.is_none_or(|r| r == room)
        });
    }

    pub fn kick_room(self: &Arc<Self>, room_id: i64, close: Close) {
        self.kick(close, |room, _| room == room_id);
    }

    pub fn kick_all(self: &Arc<Self>, close: Close) {
        self.kick(close, |_, _| true);
    }

    fn kick(self: &Arc<Self>, close: Close, hit: impl Fn(i64, i64) -> bool) {
        let mut touched = Vec::new();
        {
            let mut inner = self.lock();
            inner
                .tickets
                .retain(|_, t| !hit(t.ticket.room_id, t.ticket.user_id));
            inner.rooms.retain(|&room_id, room| {
                let before = room.len();
                room.retain(|_, conn| {
                    let out = hit(room_id, conn.person.user_id);
                    if out {
                        conn.kill(close);
                    }
                    !out
                });
                if room.len() != before {
                    touched.push(room_id);
                }
                !room.is_empty()
            });
        }
        for room_id in touched {
            self.presence_changed(room_id);
        }
    }

    // ── 접속자 ──

    /// 방 접속자(같은 회원은 한 번만, 먼저 들어온 순)
    pub fn presence(&self, room_id: i64) -> Vec<Person> {
        let inner = self.lock();
        inner.rooms.get(&room_id).map(people).unwrap_or_default()
    }

    /// 방별 접속 회원 수
    pub fn online_by_room(&self) -> HashMap<i64, usize> {
        let inner = self.lock();
        let count = |room: &HashMap<u64, Conn>| {
            let users: HashSet<i64> = room.values().map(|c| c.person.user_id).collect();
            users.len()
        };
        inner.rooms.iter().map(|(id, r)| (*id, count(r))).collect()
    }

    /// 주어진 방들의 접속 회원 수. 아무도 없는 방도 0 으로 담는다.
    pub fn online_in(&self, rooms: &[ChatRoom]) -> HashMap<i64, usize> {
        let online = self.online_by_room();
        let count = |r: &ChatRoom| (r.id, online.get(&r.id).copied().unwrap_or(0));
        rooms.iter().map(count).collect()
    }

    /// 전체 접속 회원 수(여러 방에 있어도 한 명)
    pub fn online_total(&self) -> usize {
        let inner = self.lock();
        let conns = inner.rooms.values().flat_map(HashMap::values);
        conns
            .map(|c| c.person.user_id)
            .collect::<HashSet<_>>()
            .len()
    }

    /// 접속자 변경을 잠깐 모았다가 한 번만 알린다(한꺼번에 들어올 때 폭주 방지).
    fn presence_changed(self: &Arc<Self>, room_id: i64) {
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        if !self.lock().presence_pending.insert(room_id) {
            return;
        }
        let hub = Arc::clone(self);
        runtime.spawn(async move {
            tokio::time::sleep(hub.limits.presence_delay).await;
            hub.lock().presence_pending.remove(&room_id);
            let users = hub.presence(room_id);
            let frame = serde_json::json!({
                "type": "presence", "count": users.len(), "users": users,
            });
            hub.broadcast(room_id, frame.to_string());
        });
    }

    // ── 순서·전송 제한 ──

    /// 방별 순서 잠금. 저장부터 전파까지 쥐고 있으면 저장 순서와 전파 순서가 같다.
    pub fn order(&self, room_id: i64) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(self.lock().order.entry(room_id).or_default())
    }

    /// 전송 한 번을 센다. 제한에 걸리면 `false`.
    pub fn allow_send(&self, user_id: i64) -> bool {
        self.allow_send_at(user_id, Instant::now())
    }

    fn allow_send_at(&self, user_id: i64, now: Instant) -> bool {
        let mut inner = self.lock();
        if inner.sends.len() > self.limits.total {
            inner.sends.retain(|_, log| !log.is_idle(now));
        }
        let log = inner.sends.entry(user_id).or_default();
        if log.blocked_until.is_some_and(|t| now < t) {
            return false;
        }
        log.blocked_until = None;
        while log
            .recent
            .front()
            .is_some_and(|t| now.duration_since(*t) >= RATE_WINDOW)
        {
            log.recent.pop_front();
        }
        if log.recent.len() >= RATE_MAX {
            log.recent.clear();
            log.blocked_until = Some(now + RATE_PENALTY);
            return false;
        }
        log.recent.push_back(now);
        true
    }

    /// 이 회원이 이 방에서 바로 전에 보낸 내용과 같은가
    pub fn is_repeat(&self, user_id: i64, room_id: i64, content: &str) -> bool {
        self.is_repeat_at(user_id, room_id, content, Instant::now())
    }

    fn is_repeat_at(&self, user_id: i64, room_id: i64, content: &str, now: Instant) -> bool {
        self.lock()
            .last
            .get(&(user_id, room_id))
            .is_some_and(|(hash, at)| {
                now.duration_since(*at) < REPEAT_WINDOW && *hash == hash_token(content)
            })
    }

    /// 저장한 내용을 기억한다.
    pub fn remember(&self, user_id: i64, room_id: i64, content: &str) {
        self.remember_at(user_id, room_id, content, Instant::now());
    }

    fn remember_at(&self, user_id: i64, room_id: i64, content: &str, now: Instant) {
        let mut inner = self.lock();
        if inner.last.len() > self.limits.total {
            inner
                .last
                .retain(|_, (_, at)| now.duration_since(*at) < REPEAT_WINDOW);
        }
        let entry = (hash_token(content), now);
        inner.last.insert((user_id, room_id), entry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Outbox = mpsc::Receiver<Arc<str>>;

    fn hub() -> Arc<ChatHub> {
        ChatHub::new(Limits {
            total: 6,
            per_room: 4,
            per_user: 2,
            queue: 3,
            presence_delay: Duration::from_secs(3600),
            ..Limits::default()
        })
    }

    fn who(user_id: i64) -> Person {
        Person {
            user_id,
            nickname: format!("u{user_id}"),
        }
    }

    /// 들어가서 첫 프레임까지 받은 상태로 만든다.
    fn enter(hub: &Arc<ChatHub>, room: i64, user: i64) -> Option<(Joined, Outbox)> {
        let (joined, mut rx) = hub.join(room, who(user), |p| p.len().to_string())?;
        let first = rx.try_recv().unwrap();
        assert_eq!(*first, *hub.presence(room).len().to_string());
        Some((joined, rx))
    }

    fn ticket(user_id: i64, room_id: i64) -> Ticket {
        Ticket {
            stamp: String::new(),
            user_id,
            room_id,
            rank: 1,
            ip_hash: String::new(),
        }
    }

    #[test]
    fn default_limits_follow_the_design() {
        let l = Limits::default();
        assert_eq!((l.total, l.per_room, l.per_user), (1_000, 500, 5));
        assert_eq!(l.queue, 100);
        let secs = [l.ping, l.pong, l.lifetime, l.ticket_ttl, l.auth].map(|d| d.as_secs());
        assert_eq!(secs, [30, 75, 7_200, 30, 5]);
    }

    #[test]
    fn ticket_works_once_and_only_its_hash_is_kept() {
        let hub = hub();
        let token = hub.issue_ticket(ticket(1, 7));
        assert!(token.len() >= 43, "32바이트 난수: {token}");
        assert!(!hub.lock().tickets.contains_key(&token));
        assert_eq!(hub.take_ticket(&token), Some(ticket(1, 7)));
        assert_eq!(hub.take_ticket(&token), None);
        assert_eq!(hub.take_ticket("아무거나"), None);
    }

    #[test]
    fn ticket_expires_and_is_bound_to_its_room() {
        let hub = hub();
        let now = Instant::now();
        let at = |s| now + Duration::from_secs(s);
        let a = hub.issue_ticket_at(ticket(1, 7), now);
        let b = hub.issue_ticket_at(ticket(1, 7), now);
        assert!(hub.take_ticket_at(&a, at(29)).is_some());
        assert!(hub.take_ticket_at(&b, at(30)).is_none());
        let c = hub.issue_ticket(ticket(1, 8));
        assert_eq!(
            hub.take_ticket(&c).map(|t| t.room_id),
            Some(8),
            "발급한 방만 열린다"
        );
    }

    #[test]
    fn tickets_do_not_pile_up() {
        let hub = hub();
        let first = hub.issue_ticket(ticket(1, 7));
        for _ in 0..TICKETS_PER_USER {
            hub.issue_ticket(ticket(1, 7));
        }
        assert_eq!(hub.lock().tickets.len(), TICKETS_PER_USER);
        assert!(hub.take_ticket(&first).is_none());
        hub.issue_ticket_at(ticket(2, 7), Instant::now() + Duration::from_secs(60));
        assert_eq!(hub.lock().tickets.len(), 1, "만료된 입장권 정리");
    }

    #[test]
    fn tabs_of_one_member_count_once() {
        let hub = hub();
        let (a, _ra) = enter(&hub, 1, 1).unwrap();
        let (_b, _rb) = enter(&hub, 1, 1).unwrap();
        let (_c, _rc) = enter(&hub, 1, 2).unwrap();
        assert_eq!(hub.presence(1), [who(1), who(2)]);
        assert_eq!(hub.online_by_room()[&1], 2);
        drop(a);
        assert_eq!(hub.presence(1).len(), 2, "탭 하나를 닫아도 접속 중");
        assert_eq!(hub.online_total(), 2);
    }

    #[test]
    fn connection_limits_apply() {
        let hub = hub();
        let mut keep = vec![enter(&hub, 1, 1).unwrap(), enter(&hub, 2, 1).unwrap()];
        assert!(enter(&hub, 1, 1).is_none(), "회원당 한도");
        for user in 2..=4 {
            keep.push(enter(&hub, 1, user).unwrap());
        }
        assert!(enter(&hub, 1, 5).is_none(), "방 한도");
        keep.push(enter(&hub, 2, 5).unwrap());
        assert!(enter(&hub, 3, 6).is_none(), "전체 한도");
        keep.pop();
        assert!(enter(&hub, 3, 6).is_some());
    }

    #[test]
    fn only_the_slow_connection_is_dropped() {
        let hub = hub();
        let (slow, _stuck) = enter(&hub, 1, 1).unwrap();
        let (fast, mut rx) = enter(&hub, 1, 2).unwrap();
        for i in 0..10 {
            hub.broadcast(1, i.to_string());
            assert_eq!(&*rx.try_recv().unwrap(), i.to_string());
        }
        assert_eq!(*slow.kill.borrow(), Some(Close::RECONNECT));
        assert_eq!(*fast.kill.borrow(), None);
        assert_eq!(hub.presence(1), [who(2)]);
    }

    #[test]
    fn kicks_reach_their_target_and_tickets() {
        let hub = hub();
        let (a1, _r1) = enter(&hub, 1, 1).unwrap();
        let (a2, _r2) = enter(&hub, 2, 1).unwrap();
        let (b1, _r3) = enter(&hub, 1, 2).unwrap();
        let (b2, _r4) = enter(&hub, 2, 2).unwrap();
        let mine = hub.issue_ticket(ticket(1, 1));
        let other = hub.issue_ticket(ticket(2, 2));

        hub.kick_user(1, Some(1), Close::BANNED);
        assert_eq!(*a1.kill.borrow(), Some(Close::BANNED));
        assert_eq!(*a2.kill.borrow(), None);
        assert!(hub.take_ticket(&mine).is_none());

        hub.kick_room(1, Close::CLOSED);
        assert_eq!(*b1.kill.borrow(), Some(Close::CLOSED));
        assert_eq!(*b2.kill.borrow(), None);

        hub.kick_all(Close::CLOSED);
        assert!(a2.kill.borrow().is_some() && b2.kill.borrow().is_some());
        assert_eq!(
            *a1.kill.borrow(),
            Some(Close::BANNED),
            "먼저 정한 이유 유지"
        );
        assert!(hub.take_ticket(&other).is_none());
        assert_eq!(hub.online_total(), 0);
    }

    #[test]
    fn ninth_message_in_ten_seconds_blocks_for_ten_seconds() {
        let hub = hub();
        let now = Instant::now();
        let at = |ms| now + Duration::from_millis(ms);
        for i in 0..8 {
            assert!(hub.allow_send_at(1, at(i * 1_000)));
        }
        assert!(!hub.allow_send_at(1, at(9_000)));
        assert!(!hub.allow_send_at(1, at(18_999)), "거절 시간");
        assert!(hub.allow_send_at(2, at(9_000)), "다른 회원은 무관");
        assert!(hub.allow_send_at(1, at(19_000)));

        for i in 0..20 {
            assert!(hub.allow_send_at(3, at(i * 1_250)), "10초에 8개까지는 계속");
        }
    }

    #[test]
    fn repeat_is_only_the_previous_message_in_the_room() {
        let hub = hub();
        let now = Instant::now();
        hub.remember_at(1, 1, "안녕", now);
        assert!(hub.is_repeat_at(1, 1, "안녕", now));
        assert!(!hub.is_repeat_at(1, 2, "안녕", now));
        assert!(!hub.is_repeat_at(2, 1, "안녕", now));
        assert!(!hub.is_repeat_at(1, 1, "안녕", now + REPEAT_WINDOW));
        hub.remember_at(1, 1, "다른 말", now);
        assert!(!hub.is_repeat_at(1, 1, "안녕", now));
    }

    #[tokio::test]
    async fn presence_changes_are_sent_together() {
        let hub = ChatHub::new(Limits {
            presence_delay: Duration::from_millis(50),
            ..Limits::default()
        });
        let (_a, mut rx) = enter(&hub, 1, 1).unwrap();
        let _others: Vec<_> = (2..20).map(|u| enter(&hub, 1, u).unwrap()).collect();
        let frame: serde_json::Value = serde_json::from_str(&rx.recv().await.unwrap()).unwrap();
        assert_eq!(frame["type"], "presence");
        assert_eq!(frame["count"], 19);
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert!(rx.try_recv().is_err(), "한 번으로 모아 보낸다");
    }
}
