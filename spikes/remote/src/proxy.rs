//! A counting TCP proxy for plain-HTTP endpoints (the local test servers and emulators): the
//! client talks to the proxy, which forwards to the real server and counts the bytes the server
//! sends back. So a range read is shown to fetch the range, not the object.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub struct Proxy {
    pub port: u16,
    /// Bytes from the server to clients, headers included.
    pub down: Arc<AtomicU64>,
    /// Connections accepted.
    pub connections: Arc<AtomicU64>,
}

impl Proxy {
    /// Forwards a free loopback port to `target` (`host:port`) until the process exits.
    pub fn start(target: &str) -> io::Result<Proxy> {
        let l = TcpListener::bind("127.0.0.1:0")?;
        let port = l.local_addr()?.port();
        let (down, connections) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
        let (d, c, target) = (down.clone(), connections.clone(), target.to_string());
        std::thread::spawn(move || {
            for client in l.incoming().flatten() {
                c.fetch_add(1, Relaxed);
                let Ok(server) = TcpStream::connect(&target) else {
                    continue;
                };
                let d = d.clone();
                let (c2, s2) = (client.try_clone().unwrap(), server.try_clone().unwrap());
                std::thread::spawn(move || pump(client, server, None));
                std::thread::spawn(move || pump(s2, c2, Some(d)));
            }
        });
        Ok(Proxy {
            port,
            down,
            connections,
        })
    }

    pub fn bytes(&self) -> u64 {
        self.down.load(Relaxed)
    }
}

fn pump(mut from: TcpStream, mut to: TcpStream, count: Option<Arc<AtomicU64>>) {
    let mut buf = [0u8; 65_536];
    loop {
        match from.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if let Some(c) = &count {
                    c.fetch_add(n as u64, Relaxed);
                }
                if to.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
        }
    }
    let _ = to.shutdown(Shutdown::Write);
}
