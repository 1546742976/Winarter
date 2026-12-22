use anyhow::{bail, ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};
pub trait Channel: Read + Write + Send {}
impl<T: Read + Write + Send> Channel for T {}
pub fn tcp(addr: SocketAddr) -> Result<TcpStream> {
    ensure!(addr.ip().is_loopback() && addr.port() > 0, "只允许本机连接");
    let c = TcpStream::connect_timeout(&addr, Duration::from_millis(900))?;
    c.set_read_timeout(Some(Duration::from_secs(12)))?;
    c.set_write_timeout(Some(Duration::from_secs(6)))?;
    Ok(c)
}
pub fn request(
    mut c: Box<dyn Channel>,
    token: &str,
    method: &str,
    path: &str,
    body: Option<&Value>,
) -> Result<Value> {
    ensure!(
        !token.contains(['\n', '\r']) && !path.contains(['\n', '\r', ' ']),
        "接口参数有误"
    );
    let data = body
        .map(serde_json::to_vec)
        .transpose()?
        .unwrap_or_default();
    let auth = if token.is_empty() {
        String::new()
    } else {
        format!("Authorization: Bearer {token}\r\n")
    };
    write!(c,"{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\n{auth}Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",data.len())?;
    c.write_all(&data)?;
    c.flush()?;
    let mut bytes = Vec::new();
    c.take(33554433).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 33554432, "接口返回数据过大");
    let mut headers = [httparse::EMPTY_HEADER; 48];
    let mut res = httparse::Response::new(&mut headers);
    let off = match res.parse(&bytes)? {
        httparse::Status::Complete(n) => n,
        _ => bail!("控制接口无响应"),
    };
    let status = res.code.unwrap_or_default();
    ensure!(
        (200..300).contains(&status),
        "控制接口拒绝请求 HTTP {status}"
    );
    let mut body = &bytes[off..];
    let mut decoded = vec![];
    if res.headers.iter().any(|h| {
        h.name.eq_ignore_ascii_case("transfer-encoding") && h.value.eq_ignore_ascii_case(b"chunked")
    }) {
        loop {
            let end = body
                .windows(2)
                .position(|s| s == b"\r\n")
                .context("消息不完整")?;
            let size = usize::from_str_radix(
                std::str::from_utf8(&body[..end])?
                    .split(';')
                    .next()
                    .unwrap_or(""),
                16,
            )?;
            if size == 0 {
                break;
            }
            body = &body[end + 2..];
            ensure!(size <= body.len().saturating_sub(2), "分段不完整");
            decoded.extend_from_slice(&body[..size]);
            body = &body[size + 2..];
        }
        body = &decoded;
    }
    if body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(body).context("控制接口响应无效")
}
#[derive(Clone)]
pub struct Controller {
    pub endpoint: String,
    secret: String,
}
impl Controller {
    pub fn from(cfg: &Value) -> Result<Self> {
        #[cfg(windows)]
        if let Some(p) = cfg["external-controller-pipe"]
            .as_str()
            .filter(|s| s.starts_with(r"\\.\pipe\verge-mihomo-") && !s[9..].contains(['\\', '/']))
        {
            return Ok(Self {
                endpoint: p.into(),
                secret: String::new(),
            });
        }
        #[cfg(unix)]
        if let Some(p) = cfg["external-controller-unix"]
            .as_str()
            .filter(|s| s.starts_with('/') && s.contains("verge-mihomo"))
        {
            return Ok(Self {
                endpoint: p.into(),
                secret: String::new(),
            });
        }
        let endpoint = cfg["external-controller"]
            .as_str()
            .unwrap_or_default()
            .replace("localhost:", "127.0.0.1:");
        let addr: SocketAddr = endpoint
            .parse()
            .context("请在 Verge 开启仅本机可访问的外部控制器")?;
        let secret = cfg["secret"].as_str().unwrap_or_default();
        ensure!(
            addr.ip().is_loopback() && !secret.is_empty(),
            "请使用本地控制器并设置密钥"
        );
        Ok(Self {
            endpoint,
            secret: secret.into(),
        })
    }
    fn open(&self, limit: Duration) -> Result<Box<dyn Channel>> {
        #[cfg(windows)]
        if self.endpoint.starts_with(r"\\.\pipe\") {
            use std::os::windows::fs::OpenOptionsExt;
            let c = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .security_qos_flags(0x10000)
                .open(&self.endpoint)?;
            return Ok(Box::new(c));
        }
        #[cfg(unix)]
        if self.endpoint.starts_with('/') {
            let c = std::os::unix::net::UnixStream::connect(&self.endpoint)?;
            c.set_read_timeout(Some(limit))?;
            c.set_write_timeout(Some(limit))?;
            return Ok(Box::new(c));
        }
        let c = tcp(self.endpoint.parse()?)?;
        c.set_read_timeout(Some(limit))?;
        c.set_write_timeout(Some(limit))?;
        Ok(Box::new(c))
    }
    pub fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value> {
        // A hung controller must not stop the monitor from reporting an outage.
        let limit = Duration::from_secs(if method == "PUT" { 15 } else { 3 });
        let stream = self
            .open(limit)
            .context("无法连接 Clash Verge Rev，请先启动客户端并启用规则模式")?;
        #[cfg(windows)]
        if self.endpoint.starts_with(r"\\.\pipe\") {
            // Synchronous named pipes have no socket timeouts. Run only this
            // request on a dedicated thread so cancellation cannot affect other I/O.
            use std::{os::windows::io::AsRawHandle, sync::mpsc, thread};
            use windows_sys::Win32::System::IO::CancelSynchronousIo;
            let (method, path, body) = (method.to_owned(), path.to_owned(), body.cloned());
            let secret = self.secret.clone();
            let (notify, done) = mpsc::channel();
            let worker = thread::Builder::new().spawn(move || {
                let result = request(stream, &secret, &method, &path, body.as_ref());
                let _ = notify.send(());
                result
            })?;
            let timed_out = done.recv_timeout(limit) == Err(mpsc::RecvTimeoutError::Timeout);
            if timed_out {
                while !worker.is_finished() {
                    // SAFETY: the join handle owns this OS thread until join.
                    unsafe {
                        CancelSynchronousIo(worker.as_raw_handle());
                    }
                    if done.recv_timeout(Duration::from_millis(20))
                        != Err(mpsc::RecvTimeoutError::Timeout)
                    {
                        break;
                    }
                }
            }
            let result = worker
                .join()
                .map_err(|_| anyhow::anyhow!("控制接口通信异常"))?;
            ensure!(!timed_out || result.is_ok(), "Clash 控制接口超时");
            return result;
        }
        request(stream, &self.secret, method, path, body)
    }
    pub fn get(&self, path: &str) -> Result<Value> {
        self.call("GET", path, None)
    }
    pub fn reload(&self, cfg: &Value) -> Result<()> {
        self.call(
            "PUT",
            "/configs?force=true",
            Some(&json!({"payload":serde_json::to_string(cfg)?})),
        )?;
        Ok(())
    }
}
