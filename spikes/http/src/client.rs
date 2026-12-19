//! A raw-socket HTTP/1.1 client for the tests and the benchmark, so no client library sits
//! between the measurement and the server: it sees bytes as the server writes them.

use std::io::{self, ErrorKind, Read, Write};
use std::net::TcpStream;

pub struct Conn {
    pub s: TcpStream,
    buf: Vec<u8>,
}

#[derive(Debug)]
pub struct Head {
    pub status: u16,
    pub headers: Vec<(String, String)>,
}

impl Head {
    pub fn get(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }

    fn chunked(&self) -> bool {
        self.get("transfer-encoding")
            .is_some_and(|v| v.eq_ignore_ascii_case("chunked"))
    }
}

impl Conn {
    pub fn open(port: u16) -> io::Result<Conn> {
        let s = TcpStream::connect(("127.0.0.1", port))?;
        s.set_nodelay(true)?;
        Ok(Conn { s, buf: Vec::new() })
    }

    /// Sends a request with `Host: 127.0.0.1:<port>` and the given headers and body.
    pub fn send(
        &mut self,
        method: &str,
        target: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> io::Result<()> {
        let port = self.s.peer_addr()?.port();
        let mut r = format!("{method} {target} HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\n");
        for (k, v) in headers {
            r += &format!("{k}: {v}\r\n");
        }
        if !body.is_empty() || method == "POST" {
            r += &format!("content-length: {}\r\n", body.len());
        }
        r += "\r\n";
        self.s.write_all(r.as_bytes())?;
        self.s.write_all(body)
    }

    fn fill(&mut self) -> io::Result<()> {
        let mut c = [0u8; 65_536];
        match self.s.read(&mut c)? {
            0 => Err(ErrorKind::UnexpectedEof.into()),
            n => {
                self.buf.extend_from_slice(&c[..n]);
                Ok(())
            }
        }
    }

    fn line(&mut self) -> io::Result<String> {
        loop {
            if let Some(i) = self.buf.windows(2).position(|w| w == b"\r\n") {
                let l = String::from_utf8_lossy(&self.buf[..i]).into_owned();
                self.buf.drain(..i + 2);
                return Ok(l);
            }
            self.fill()?;
        }
    }

    fn take(&mut self, n: usize) -> io::Result<Vec<u8>> {
        while self.buf.len() < n {
            self.fill()?;
        }
        Ok(self.buf.drain(..n).collect())
    }

    pub fn head(&mut self) -> io::Result<Head> {
        let status = self.line()?;
        let status = status
            .split(' ')
            .nth(1)
            .and_then(|c| c.parse().ok())
            .ok_or(ErrorKind::InvalidData)?;
        let mut headers = Vec::new();
        loop {
            let l = self.line()?;
            if l.is_empty() {
                return Ok(Head { status, headers });
            }
            let (k, v) = l.split_once(':').ok_or(ErrorKind::InvalidData)?;
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }

    /// The next chunk of a chunked body; `None` after the last.
    pub fn chunk(&mut self) -> io::Result<Option<Vec<u8>>> {
        let size = self.line()?;
        let n = usize::from_str_radix(size.split(';').next().unwrap_or("").trim(), 16)
            .map_err(|_| io::Error::from(ErrorKind::InvalidData))?;
        if n == 0 {
            self.line()?;
            return Ok(None);
        }
        let data = self.take(n)?;
        self.line()?;
        Ok(Some(data))
    }

    /// The whole body of a response with this head.
    pub fn body(&mut self, head: &Head) -> io::Result<Vec<u8>> {
        if head.chunked() {
            let mut all = Vec::new();
            while let Some(c) = self.chunk()? {
                all.extend_from_slice(&c);
            }
            return Ok(all);
        }
        match head.get("content-length").and_then(|v| v.parse().ok()) {
            Some(n) => self.take(n),
            None => {
                // Until the server closes.
                loop {
                    match self.fill() {
                        Ok(()) => {}
                        Err(e) if e.kind() == ErrorKind::UnexpectedEof => {
                            return Ok(std::mem::take(&mut self.buf));
                        }
                        Err(e) => return Err(e),
                    }
                }
            }
        }
    }

    /// Reads a chunked body to its end without keeping it; its length.
    pub fn drain(&mut self) -> io::Result<u64> {
        let mut n = 0;
        while let Some(c) = self.chunk()? {
            n += c.len() as u64;
        }
        Ok(n)
    }

    /// Reads whatever arrives next, chunk framing included: for watching an event stream as it
    /// arrives.
    pub fn raw(&mut self) -> io::Result<Vec<u8>> {
        if self.buf.is_empty() {
            self.fill()?;
        }
        Ok(std::mem::take(&mut self.buf))
    }
}
