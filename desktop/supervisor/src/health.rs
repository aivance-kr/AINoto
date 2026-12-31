//! `/readyz` 확인. 이 PC 안의 서버만 보므로 HTTP 클라이언트 의존성 없이 상태 줄만 읽는다.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(2);

pub fn ready(port: u16) -> bool {
    probe(port).unwrap_or(false)
}

fn probe(port: u16) -> std::io::Result<bool> {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut s = TcpStream::connect_timeout(&addr, TIMEOUT)?;
    s.set_read_timeout(Some(TIMEOUT))?;
    s.set_write_timeout(Some(TIMEOUT))?;
    write!(
        s,
        "GET /readyz HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )?;
    let mut head = [0u8; 12];
    s.read_exact(&mut head)?;
    Ok(head.starts_with(b"HTTP/1.") && &head[8..] == b" 200")
}

/// 다른 프로그램이 이 포트를 쓰고 있지 않은지 본다. 쓰고 있으면 그 응답을 우리 서버로 오인할 수 있다.
///
/// 윈도우는 다른 프로그램이 `0.0.0.0` 으로 연 포트에도 `127.0.0.1` 로는 열 수 있어 연결도 해 본다.
/// `0.0.0.0` 으로 열어 보면 Desk 이름으로 방화벽 허용 창이 뜬다.
pub fn port_is_free(port: u16) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    TcpListener::bind(addr).is_ok()
        && TcpStream::connect_timeout(&addr, Duration::from_millis(200)).is_err()
}

/// `port` 다음부터 비어 있는 포트를 찾는다.
pub fn next_free_port(port: u16) -> Option<u16> {
    (port.max(1023)..u16::MAX)
        .map(|p| p + 1)
        .take(100)
        .find(|p| crate::settings::check_port(*p).is_ok() && port_is_free(*p))
}
