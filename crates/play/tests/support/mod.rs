//! What the tests with a host of their own share.

use std::io::Read;
use std::net::TcpStream;

/// One RTSP request, its body as long as its `Content-length` says.
pub fn request(conn: &mut TcpStream) -> String {
    let mut got = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        let text = String::from_utf8_lossy(&got);
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = head
                .lines()
                .find_map(|l| l.strip_prefix("Content-length: "))
                .map_or(0, |n| n.trim().parse().expect("a length"));
            if body.len() >= length {
                return text.into_owned();
            }
        }
        let n = conn.read(&mut buf).expect("read");
        assert!(n > 0, "a cut request: {text:?}");
        got.extend_from_slice(&buf[..n]);
    }
}
