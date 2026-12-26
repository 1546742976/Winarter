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
#[cfg(any(windows, test))]
const SIDECAR_PIPE: &str = r"\\.\pipe\verge-mihomo-sidecar-release-";
#[cfg(any(windows, test))]
const SERVICE_PIPE: &str = r"\\.\pipe\verge-mihomo-production-";

// Verge Rev 2.6 can override the YAML pipe with -ext-ctl-pipe when its
// service starts Mihomo. Only try the paired name for this exact owner.
// Never enumerate other users' pipes or retry a write on another endpoint.
#[cfg(any(windows, test))]
fn resolve_pipe(configured: &str, missing: impl Fn(&str) -> bool) -> String {
    let other = if let Some(owner) = configured.strip_prefix(SIDECAR_PIPE) {
        Some((SERVICE_PIPE, owner))
    } else {
        configured
            .strip_prefix(SERVICE_PIPE)
            .map(|owner| (SIDECAR_PIPE, owner))
    };
    if let Some((prefix, owner)) = other {
        if owner.len() == 64 && owner.bytes().all(|c| c.is_ascii_hexdigit()) && missing(configured)
        {
            let candidate = format!("{prefix}{owner}");
            if !missing(&candidate) {
                return candidate;
            }
        }
    }
    configured.into()
}

#[cfg(windows)]
fn pipe_missing(name: &str) -> bool {
    use windows_sys::Win32::System::Pipes::WaitNamedPipeW;
    let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: wide is NUL-terminated and remains alive until the call returns.
    // A busy pipe or a permissions error must not trigger a switch.
    let ready = unsafe { WaitNamedPipeW(wide.as_ptr(), 50) };
    ready == 0 && std::io::Error::last_os_error().kind() == std::io::ErrorKind::NotFound
}

#[derive(Clone)]
pub struct Controller {
    endpoint: String,
    secret: String,
}
impl Controller {
    pub fn from(cfg: &Value) -> Result<Self> {
        #[cfg(windows)]
        if let Some(p) = cfg["external-controller-pipe"].as_str().filter(|s| {
            s.starts_with(r"\\.\pipe\verge-mihomo-") && !s[9..].contains(['\\', '/', '\0'])
        }) {
            return Ok(Self {
                endpoint: resolve_pipe(p, pipe_missing),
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
    pub fn transport(&self) -> &'static str {
        #[cfg(windows)]
        if self.endpoint.starts_with(SERVICE_PIPE) {
            return "servicePipe";
        } else if self.endpoint.starts_with(r"\\.\pipe\") {
            return "pipe";
        }
        #[cfg(unix)]
        if self.endpoint.starts_with('/') {
            return "unix";
        }
        "http"
    }
    fn open(&self, limit: Duration) -> Result<Box<dyn Channel>> {
        #[cfg(windows)]
        if self.endpoint.starts_with(r"\\.\pipe\") {
            use std::os::windows::fs::OpenOptionsExt;
            use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
            // Concurrent health probes may reach a pipe before Mihomo has
            // accepted the previous client. Only retry opening that exact
            // pipe, before any request bytes have been sent.
            let mut options = std::fs::OpenOptions::new();
            options.read(true).write(true).security_qos_flags(0x10000);
            let start = std::time::Instant::now();
            loop {
                match options.open(&self.endpoint) {
                    Ok(c) => return Ok(Box::new(c)),
                    Err(e)
                        if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                            && start.elapsed() < Duration::from_millis(250) =>
                    {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(e) => return Err(e.into()),
                }
            }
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
        let stream = self.open(limit).with_context(|| match self.transport() {
            "pipe" | "servicePipe" => {
                "已找到 Clash Verge Rev 配置，暂时无法连接内核管道，将自动重试"
            }
            _ => "无法连接 Clash Verge Rev，请检查内核是否正在运行",
        })?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_configured_pipe_and_tracks_service_switches() {
        let owner = "a0B1".repeat(16);
        let sidecar = format!("{SIDECAR_PIPE}{owner}");
        let service = format!("{SERVICE_PIPE}{owner}");
        assert_eq!(resolve_pipe(&sidecar, |_| false), sidecar);
        assert_eq!(resolve_pipe(&sidecar, |_| true), sidecar);
        assert_eq!(resolve_pipe(&sidecar, |p| p != service), service);
        assert_eq!(resolve_pipe(&service, |p| p != sidecar), sidecar);
        let other_user = format!("{SERVICE_PIPE}{}", "f".repeat(64));
        assert_eq!(resolve_pipe(&sidecar, |p| p != other_user), sidecar);
    }

    #[test]
    fn skips_unrecognized_pipe_formats() {
        for name in [
            format!("{SIDECAR_PIPE}{}", "a".repeat(63)),
            format!("{SIDECAR_PIPE}{}", "f".repeat(65)),
            format!("{SIDECAR_PIPE}{}", "z".repeat(64)),
            format!(r"\\.\pipe\other-{}", "b".repeat(64)),
        ] {
            assert_eq!(resolve_pipe(&name, |_| panic!("unexpected probe")), name);
        }
    }
}
