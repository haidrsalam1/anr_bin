//! A tiny HTTP server with byte ranges and simulated interruptions.
use anr_core::releases::{Asset, ReleaseClient};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Default)]
struct State {
    files: HashMap<String, Vec<u8>>,
    requests: Vec<(String, String)>,
    cut: HashMap<String, usize>,
}

pub struct Server {
    base: String,
    state: Arc<Mutex<State>>,
}

impl Server {
    pub async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}/", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let shared = state.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut request = vec![];
                while !request.ends_with(b"\r\n\r\n") {
                    let mut byte = [0];
                    if socket.read(&mut byte).await.unwrap_or(0) == 0 {
                        break;
                    }
                    request.push(byte[0]);
                }
                let request = String::from_utf8(request).unwrap();
                let name = request.split([' ', '?']).nth(1).unwrap_or("/")[1..].to_owned();
                let answer = {
                    let mut state = shared.lock().unwrap();
                    state.requests.push((name.clone(), request.clone()));
                    let cut = state.cut.remove(&name);
                    match state.files.get(&name) {
                        None => b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n".to_vec(),
                        Some(data) => {
                            let lower = request.to_lowercase();
                            let from: usize = lower
                                .split("range: bytes=")
                                .nth(1)
                                .and_then(|r| r.split('-').next()?.parse().ok())
                                .unwrap_or(0);
                            let status = if from > 0 { "206 Partial Content" } else { "200 OK" };
                            let body = &data[from..];
                            let mut out = format!(
                                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                                body.len()
                            )
                            .into_bytes();
                            out.extend(&body[..cut.unwrap_or(body.len()).min(body.len())]);
                            out
                        }
                    }
                };
                let _ = socket.write_all(&answer).await;
                let _ = socket.shutdown().await;
            }
        });
        Self { base, state }
    }

    pub fn put(&self, name: &str, data: Vec<u8>) {
        self.state.lock().unwrap().files.insert(name.into(), data);
    }
    /// The next answer for `name` ends after `bytes`.
    pub fn cut_next(&self, name: &str, bytes: usize) {
        self.state.lock().unwrap().cut.insert(name.into(), bytes);
    }
    pub fn requests(&self, name: &str) -> Vec<String> {
        self.state.lock().unwrap().requests.iter().filter(|(n, _)| n == name).map(|(_, r)| r.clone()).collect()
    }
    pub fn client(&self) -> ReleaseClient {
        ReleaseClient::new(&format!("{}api", self.base), &self.base).unwrap()
    }
}

pub fn asset(server: &Server, name: &str, size: usize) -> Asset {
    Asset { name: name.into(), size: size as u64, browser_download_url: format!("{}{name}", server.base), digest: None }
}
