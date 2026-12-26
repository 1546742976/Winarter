use crate::{discovery, engine::Engine, http, storage};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    net::SocketAddr,
    process::Command,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use uuid::Uuid;
#[derive(Serialize, Deserialize, Default)]
struct Endpoint {
    port: u16,
    token: String,
}
pub fn hidden(exe: impl AsRef<std::ffi::OsStr>) -> Command {
    let cmd = Command::new(exe);
    #[cfg(windows)]
    let cmd = {
        let mut cmd = cmd;
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
        cmd
    };
    cmd
}
#[cfg(windows)]
pub fn windows_powershell() -> Result<Command> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf};
    use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
    let mut buf = [0u16; 1024];
    // SAFETY: the API receives the full writable capacity in UTF-16 units.
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    ensure!(len > 0 && len < buf.len(), "无法定位 Windows 系统目录");
    let system = PathBuf::from(OsString::from_wide(&buf[..len]));
    let shell = system.join(r"WindowsPowerShell\v1.0");
    let mut cmd = hidden(shell.join("powershell.exe"));
    // PowerShell 7's inherited module path can hide 5.1's Get-FileHash.
    // The Guard installer should also never load per-user modules as admin.
    cmd.current_dir(system)
        .env("PSModulePath", shell.join("Modules"))
        .args(["-NoProfile", "-NonInteractive"]);
    Ok(cmd)
}

#[cfg(all(test, windows))]
#[test]
fn powershell_finds_system_modules_for_the_installer_and_monitor() {
    let out = windows_powershell().unwrap()
        .args(["-Command", "$ErrorActionPreference='Stop'; Get-Command Get-FileHash,Get-CimInstance,Get-Service,ConvertFrom-Json,Start-Process | Out-Null; if ($PSVersionTable.PSVersion.Major -ne 5) {exit 2}"])
        .output().unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
pub fn single(name: &str) -> Result<fs::File> {
    let dir = storage::home()?;
    fs::create_dir_all(&dir)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join(name))?;
    fs2::FileExt::try_lock_exclusive(&lock).context("已经运行")?;
    Ok(lock)
}
fn send(req: &Value) -> Result<Value> {
    send_with_timeout(req, Duration::from_secs(50))
}
// Do not create a lock (or even a data directory) from a read-only MCP call.
// The worker owns this lock from before initialization through final cleanup.
fn worker_running() -> Result<bool> {
    lock_held(&storage::home()?.join("worker.lock"))
}
fn lock_held(path: &std::path::Path) -> Result<bool> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    match fs2::FileExt::try_lock_exclusive(&file) {
        Ok(()) => Ok(false),
        Err(e) if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() => Ok(true),
        Err(e) => Err(e.into()),
    }
}
pub(crate) enum Monitor {
    Ready(Value),
    Busy,
    Stopped,
    Unknown,
}
fn monitor_failure(error: &anyhow::Error, running: Result<bool>) -> Monitor {
    use std::io::ErrorKind;
    match running {
        Ok(false) => Monitor::Stopped,
        Ok(true)
            if error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock)
            }) =>
        {
            Monitor::Busy
        }
        _ => Monitor::Unknown,
    }
}
pub(crate) fn monitor_state() -> Monitor {
    match send_with_timeout(
        &json!({"op":"proxyState","monitor":true}),
        Duration::from_secs(3),
    ) {
        Ok(s) if s["busy"] == true => Monitor::Busy,
        Ok(s) if s["online"].is_boolean() && s["rev"].is_u64() => Monitor::Ready(s),
        Ok(_) => Monitor::Unknown,
        Err(e) => monitor_failure(&e, worker_running()),
    }
}
fn send_with_timeout(req: &Value, timeout: Duration) -> Result<Value> {
    let ep: Endpoint = storage::load("service.json")?;
    ensure!(ep.port > 0 && ep.token.len() >= 32, "服务未运行");
    let c = http::tcp(SocketAddr::from(([127, 0, 0, 1], ep.port)))?;
    c.set_read_timeout(Some(timeout))?;
    let mut res = http::request(Box::new(c), &ep.token, "POST", "/rpc", Some(req))?;
    if let Some(e) = res["error"].as_str() {
        bail!("{e}")
    }
    Ok(res["data"].take())
}
pub fn call(req: &Value) -> Result<Value> {
    if req["op"] == "apps" {
        return Ok(json!(discovery::discover()));
    }
    if req["op"] == "retryProxy" && !worker_running()? {
        start()?;
    }
    send(req)
}
fn stop_and_confirm(
    mut running: impl FnMut() -> Result<bool>,
    shutdown: impl FnOnce() -> Result<Value>,
    timeout: Duration,
) -> Result<()> {
    if !running()? {
        return Ok(());
    }
    match shutdown() {
        Ok(ack) => ensure!(ack == true, "后台未确认退出"),
        Err(e) if running()? => return Err(e.context("后台拒绝退出，请检查临时规则恢复状态")),
        Err(_) => return Ok(()), // Another window completed the shutdown first.
    }
    let start = Instant::now();
    while running()? {
        ensure!(start.elapsed() < timeout, "后台未能及时退出，请稍后重试");
        std::thread::sleep(Duration::from_millis(60));
    }
    Ok(())
}
pub fn stop_worker(upgrade: bool) -> Result<()> {
    if upgrade {
        crate::guard::check_upgrade()?;
    }
    stop_and_confirm(
        worker_running,
        || send(&json!({"op":"shutdown","upgrade":upgrade})),
        Duration::from_secs(10),
    )?;
    if upgrade {
        // A legacy worker has no upgrade-aware shutdown path. Verify the
        // service processed its final policy before the installer proceeds.
        crate::guard::confirm_upgrade()?;
    }
    Ok(())
}
pub fn quit_ui() -> Result<()> {
    if worker_running()? {
        send(&json!({"op":"quitUi"}))?;
    }
    Ok(())
}
pub fn start() -> Result<()> {
    if send(&json!({"op":"ping"})).is_ok() {
        return Ok(());
    }
    hidden(std::env::current_exe()?).arg("--worker").spawn()?;
    for _ in 0..80 {
        std::thread::sleep(Duration::from_millis(100));
        if send(&json!({"op":"ping"})).is_ok() {
            return Ok(());
        }
    }
    bail!("后台启动失败，请检查本地配置或服务状态")
}
// The uninstaller uses the same guarded, version-checked restore operation
// as the desktop. Never overwrite a script changed in another application.
pub fn restore_for_removal() -> Result<()> {
    let db: Value = storage::load("state.json")?;
    if db["link"].is_null() && !crate::verge::has_pending()? {
        return Ok(());
    }
    let running = send(&json!({"op":"ping"})).is_ok();
    if !running {
        start()?;
    }
    let result = (|| -> Result<()> {
        let state = send(&json!({"op":"refresh"}))?;
        ensure!(
            state["recoveryPending"] != true && !crate::verge::has_pending()?,
            "订阅事务仍未恢复，请先启动 Clash 并重新检测"
        );
        if state["linked"] == true {
            let op = if state["online"] == true {
                "unlink"
            } else {
                "restoreOffline"
            };
            let updated = send(&json!({"op":op,"rev":state["rev"]}))?;
            ensure!(updated["linked"] == false, "订阅仍在使用");
        }
        ensure!(!crate::verge::has_pending()?, "订阅恢复尚未完成");
        Ok(())
    })();
    if !running {
        let _ = send(&json!({"op":"shutdown"}));
    }
    result
}
pub fn serve() -> Result<()> {
    let _lock = single("worker.lock")?;
    let mut engine = Engine::start()?;
    engine.tick();
    #[cfg(any(target_os = "macos", test))]
    let mut safari = storage::load::<crate::safari::Pairing>("safari.json").unwrap_or_default();
    #[cfg(any(target_os = "macos", test))]
    let port = if safari.enabled(safari.port) {
        safari.port
    } else {
        0
    };
    #[cfg(not(any(target_os = "macos", test)))]
    let port = 0;
    let server = tiny_http::Server::http(("127.0.0.1", port))
        .or_else(|_| tiny_http::Server::http("127.0.0.1:0"))
        .map_err(|_| anyhow::anyhow!("本机接口不可用"))?;
    let endpoint = Endpoint {
        port: server.server_addr().to_ip().unwrap().port(),
        token: Uuid::new_v4().to_string() + &Uuid::new_v4().to_string(),
    };
    storage::save("service.json", &endpoint)?;
    let auth = format!("Bearer {}", endpoint.token);
    let engine = Arc::new(Mutex::new(engine));
    let exit = Arc::new(AtomicBool::new(false));
    #[cfg(windows)]
    let direct_thread = {
        let watcher = engine.clone();
        let quit = exit.clone();
        std::thread::spawn(move || crate::direct::watch(watcher, quit))
    };
    #[cfg(windows)]
    {
        let games = engine.clone();
        let done = exit.clone();
        std::thread::spawn(move || {
            let mut scanner = crate::games::Scanner::default();
            while !done.load(Ordering::Relaxed) {
                // Process enumeration and file I/O must not hold the engine
                // lock or stall the guard heartbeat.
                let wanted = games.lock().is_ok_and(|e| e.should_scan_games());
                if wanted {
                    let sample = scanner.scan();
                    if let Ok(mut e) = games.lock() {
                        e.games_detected(sample)
                    }
                }
                std::thread::sleep(Duration::from_millis(if wanted { 2500 } else { 900 }));
            }
        });
    }
    let mon = engine.clone();
    let stop = exit.clone();
    std::thread::spawn(move || {
        while !stop.load(Ordering::Relaxed) {
            std::thread::sleep(Duration::from_millis(1100));
            if let Ok(mut s) = mon.lock() {
                if !s.exiting {
                    s.tick()
                }
            }
        }
    });
    while !exit.load(Ordering::Relaxed) {
        let Some(mut request) = server.recv_timeout(Duration::from_millis(800))? else {
            continue;
        };
        if request.method() != &tiny_http::Method::Post
            || request.body_length().is_none_or(|n| n > 2_000_000)
            || request.headers().iter().any(|h| h.field.equiv("Origin"))
        {
            let _ = request.respond(tiny_http::Response::empty(403));
            continue;
        }
        #[cfg(any(target_os = "macos", test))]
        if request.url() == "/safari" && safari.enabled(endpoint.port) {
            let mut bytes = Vec::new();
            let result = request
                .as_reader()
                .take(800_001)
                .read_to_end(&mut bytes)
                .ok()
                .filter(|n| *n <= 800_000)
                .and_then(|_| {
                    safari
                        .exchange(&bytes, |mut data| {
                            if let Some(fields) = data.as_object_mut() {
                                fields.remove("browserPath");
                            }
                            if data["kind"] == "open" {
                                hidden(std::env::current_exe()?).spawn()?;
                                return Ok(json!({"ok":true}));
                            }
                            engine
                                .lock()
                                .map_err(|_| anyhow::anyhow!("后台异常"))?
                                .handle(data)
                        })
                        .ok()
                });
            if let Some(body) = result {
                let _ = request.respond(tiny_http::Response::from_data(body));
            } else {
                let _ = request.respond(tiny_http::Response::empty(403));
            }
            continue;
        }
        if request.url() != "/rpc"
            || !request
                .headers()
                .iter()
                .any(|h| h.field.equiv("Authorization") && h.value.as_str() == auth)
        {
            let _ = request.respond(tiny_http::Response::empty(403));
            continue;
        }
        let result = (|| -> Result<Value> {
            let data: Value = serde_json::from_reader(request.as_reader().take(2_000_001))?;
            #[cfg(any(target_os = "macos", test))]
            if data["op"] == "safariPair" {
                return safari.change(endpoint.port, data["on"] == true);
            }
            if data["op"] == "ping" {
                return Ok(json!(true));
            }
            if data["op"] == "retryProxy" {
                return Engine::retry_proxy(&engine);
            }
            if data["op"] == "proxyState" && data["monitor"] == true {
                return match engine.try_lock() {
                    Ok(mut e) => e.handle(data),
                    Err(std::sync::TryLockError::WouldBlock) => Ok(json!({"busy":true})),
                    Err(_) => bail!("后台状态异常"),
                };
            }
            let mut e = engine.lock().map_err(|_| anyhow::anyhow!("后台状态异常"))?;
            let result = e.handle(data);
            if e.exiting {
                exit.store(true, Ordering::Relaxed)
            }
            result
        })();
        let body = match result {
            Ok(data) => json!({"data":data}),
            Err(e) => json!({"error":e.to_string()}),
        };
        let _ = request.respond(
            tiny_http::Response::from_string(body.to_string()).with_header(
                tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
            ),
        );
    }
    // A normal stop releases browser protection. An unexpected crash must
    // not silently clear active site blocks just because the port is gone.
    #[cfg(windows)]
    let _ = direct_thread.join();
    storage::save("service.json", &Endpoint::default())?;
    Ok(())
}
pub fn native() -> Result<()> {
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut last_open = None::<Instant>;
    let browser_path = discovery::native_browser_path();
    #[cfg(windows)]
    let mut legacy_edge = (std::env::args().nth(1).as_deref() == Some(crate::platform::CHROME)
        && browser_path
            .as_deref()
            .is_some_and(crate::rules::edge::is_edge))
    .then(Instant::now);
    loop {
        let mut length = [0; 4];
        if input.read_exact(&mut length).is_err() {
            break;
        }
        let n = u32::from_le_bytes(length) as usize;
        ensure!(n <= 512 * 1024, "请求过大");
        let mut bytes = vec![0; n];
        input.read_exact(&mut bytes)?;
        let mut data: Value = serde_json::from_slice(&bytes)?;
        ensure!(data.is_object(), "消息无效");
        data["op"] = json!("extension");
        // Only the host can establish the parent executable. Never accept a
        // path supplied by extension messages, including when lookup failed.
        data["browserPath"] = json!(browser_path);
        let reply = if data["kind"] == "open" {
            if last_open.is_none_or(|t| t.elapsed().as_secs() > 2) {
                hidden(std::env::current_exe()?).spawn()?;
                last_open = Some(Instant::now())
            }
            json!({"ok":true})
        } else {
            send(&data).unwrap_or_else(|e| {
                if data["kind"] == "sync"
                    && matches!(storage::load::<Option<Endpoint>>("service.json"),Ok(Some(ep)) if ep.port == 0 && ep.token.is_empty()) {
                    json!({"exit":true,"protect":false,"rules":[]})
                } else {
                    json!({"error":e.to_string()})
                }
            })
        };
        let mut msg = serde_json::to_vec(&reply)?;
        if msg.len() > 990_000 {
            msg = serde_json::to_vec(&json!({"error":"响应过大，请在桌面端操作"}))?
        }
        output.write_all(&(msg.len() as u32).to_le_bytes())?;
        output.write_all(&msg)?;
        output.flush()?;
        #[cfg(windows)]
        if legacy_edge.is_some_and(|t| crate::edge_sync::legacy_needed(&data, &reply, t.elapsed()))
        {
            legacy_edge = None;
            let _ = crate::edge_sync::sync(false);
        }
        if reply["exit"] == true {
            break;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    #[test]
    fn lock_probe_is_read_only_and_waits_for_the_worker_to_release_it() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("worker.lock");
        assert!(!lock_held(&path)?);
        assert!(!path.exists());
        let held = fs::File::create(&path)?;
        fs2::FileExt::try_lock_exclusive(&held)?;
        assert!(lock_held(&path)?);
        drop(held);
        assert!(!lock_held(&path)?);
        Ok(())
    }

    #[test]
    fn shutdown_requires_acknowledgement_and_lock_release() {
        stop_and_confirm(|| Ok(false), || panic!("stopped already"), Duration::ZERO).unwrap();
        let refusal = stop_and_confirm(|| Ok(true), || bail!("游戏端口恢复失败"), Duration::ZERO)
            .unwrap_err();
        assert!(format!("{refusal:#}").contains("游戏端口恢复失败"));
        assert!(stop_and_confirm(|| Ok(true), || Ok(json!(false)), Duration::ZERO).is_err());
        assert!(stop_and_confirm(|| Ok(true), || Ok(json!(true)), Duration::ZERO).is_err());
        let mut held = [true, false].into_iter();
        stop_and_confirm(
            || Ok(held.next().unwrap()),
            || Ok(json!(true)),
            Duration::ZERO,
        )
        .unwrap();
    }

    #[test]
    fn monitor_distinguishes_busy_from_absent_and_unknown() {
        for kind in [ErrorKind::TimedOut, ErrorKind::WouldBlock] {
            let err = Error::from(kind).into();
            assert!(matches!(monitor_failure(&err, Ok(true)), Monitor::Busy));
            assert!(matches!(monitor_failure(&err, Ok(false)), Monitor::Stopped));
            assert!(matches!(
                monitor_failure(&err, Err(anyhow::anyhow!("no access"))),
                Monitor::Unknown
            ));
        }
        let invalid = anyhow::anyhow!("unexpected worker response");
        assert!(matches!(
            monitor_failure(&invalid, Ok(true)),
            Monitor::Unknown
        ));
    }
}
