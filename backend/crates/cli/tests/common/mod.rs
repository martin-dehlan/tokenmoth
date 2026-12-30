//! A local stand-in for the API, shared by the CLI tests.

use std::io::{BufRead, BufReader, Read, Write};
use std::sync::mpsc::{channel, Receiver};
use std::time::Duration;

/// Answers 202 to everything and passes on "METHOD path body". `during` runs while the
/// client waits for the answer.
pub fn api(during: impl Fn() + Send + 'static) -> (String, Receiver<String>) {
    api_answering(move |_| {
        during();
        202
    })
}

/// Like `api`, with the status `answer` picks for "METHOD path body".
pub fn api_answering(answer: impl Fn(&str) -> u16 + Send + 'static) -> (String, Receiver<String>) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut reader = BufReader::new(stream.unwrap());
            let mut first = String::new();
            reader.read_line(&mut first).unwrap();
            let mut len = 0;
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap();
                }
                if h.trim().is_empty() {
                    break;
                }
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            let line = first.trim().trim_end_matches(" HTTP/1.1");
            let request = format!("{line} {}", String::from_utf8(body).unwrap());
            let _ = tx.send(request.clone());
            let status = answer(&request);
            let json = if line.starts_with("GET ") { "[]" } else { "" };
            let _ = write!(
                reader.get_mut(),
                "HTTP/1.1 {status} Made up\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{json}",
                json.len()
            );
        }
    });
    (url, rx)
}

pub fn next(rx: &Receiver<String>) -> String {
    rx.recv_timeout(Duration::from_secs(20)).expect("a request")
}
