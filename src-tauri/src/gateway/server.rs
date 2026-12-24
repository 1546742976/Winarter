use super::{owner, traffic::Flow, Hub, Route};
use anyhow::{ensure, Result};
use http_body_util::{combinators::UnsyncBoxBody, BodyExt, Empty};
use hyper::{
    body::{Bytes, Incoming},
    client,
    header::{self, HeaderMap, HeaderValue},
    server::conn::http1,
    service::service_fn,
    Method, Request, Response, StatusCode, Uri,
};
use hyper_util::rt::{TokioIo, TokioTimer};
use std::{
    convert::Infallible,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::{atomic::Ordering, Arc},
    time::Duration,
};
use tokio::{
    net::{lookup_host, TcpListener, TcpStream},
    runtime::Runtime,
    sync::Semaphore,
    task::JoinHandle,
    time::timeout,
};

type Body = UnsyncBoxBody<Bytes, hyper::Error>;
const OPEN: Duration = Duration::from_secs(15);

// Dropping the accept task stops new requests. Existing tunnels drain in
// the worker runtime even if the switch is turned off mid-game.
#[derive(Default)]
pub(crate) struct Service {
    worker: Option<Runtime>,
    listener: Option<(u16, JoinHandle<()>)>,
}
impl Service {
    pub(crate) fn start(&mut self, port: u16, hub: Hub) -> Result<u16> {
        if let Some((bound, task)) = &self.listener {
            if !task.is_finished() && (port == 0 || port == *bound) {
                return Ok(*bound);
            }
        }
        self.stop();
        if self.worker.is_none() {
            self.worker = Some(
                tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .max_blocking_threads(12)
                    .enable_all()
                    .build()?,
            );
        }
        let runtime = self.worker.as_ref().unwrap();
        let _guard = runtime.enter();
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{
            setsockopt, SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
        };
        let tcp = tokio::net::TcpSocket::new_v4()?;
        let enabled = 1i32;
        // SAFETY: the socket is owned and not yet bound. Winsock reads
        // one DWORD synchronously. No other local listener may reuse it.
        let result = unsafe {
            setsockopt(
                tcp.as_raw_socket() as _,
                SOL_SOCKET,
                SO_EXCLUSIVEADDRUSE,
                std::ptr::addr_of!(enabled).cast(),
                size_of_val(&enabled) as i32,
            )
        };
        ensure!(result == 0, "无法独占本机端口");
        tcp.bind(SocketAddr::from((Ipv4Addr::LOCALHOST, port)))?;
        let listener = tcp.listen(512)?;
        let bound = listener.local_addr()?.port();
        self.listener = Some((bound, runtime.spawn(accept(listener, hub))));
        Ok(bound)
    }
    pub(crate) fn stop(&mut self) {
        if let Some((_, task)) = self.listener.take() {
            task.abort()
        }
    }
}

async fn accept(listener: TcpListener, hub: Hub) {
    let limit = Arc::new(Semaphore::new(1536));
    loop {
        let Ok((socket, remote)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_millis(100)).await;
            continue;
        };
        let Ok(slot) = limit.clone().try_acquire_owned() else {
            continue;
        };
        let Ok(local) = socket.local_addr() else {
            continue;
        };
        let hub = hub.clone();
        tokio::spawn(async move {
            let Ok(Ok(app)) =
                tokio::task::spawn_blocking(move || owner::application(local, remote)).await
            else {
                return;
            };
            let _ = socket.set_nodelay(true);
            let slot = Arc::new(slot);
            let serve = service_fn(move |req| {
                let hub = hub.clone();
                let app = app.clone();
                let slot = slot.clone();
                async move {
                    let result = handle(req, app, remote.port(), hub, slot)
                        .await
                        .unwrap_or_else(|_| empty(StatusCode::BAD_GATEWAY));
                    Ok::<_, Infallible>(result)
                }
            });
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(10))
                .max_buf_size(65536)
                .serve_connection(TokioIo::new(socket), serve)
                .with_upgrades()
                .await;
        });
    }
}

fn empty(status: StatusCode) -> Response<Body> {
    let mut res = Response::new(
        Empty::<Bytes>::new()
            .map_err(|never| match never {})
            .boxed_unsync(),
    );
    *res.status_mut() = status;
    res
}

struct Destination {
    host: String,
    port: u16,
}

fn address_allowed(ip: IpAddr) -> bool {
    let ip = ip.to_canonical();
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    match ip {
        IpAddr::V4(addr) => {
            !addr.is_link_local()
                && !addr.is_broadcast()
                && !addr.is_private()
                && addr.octets()[0] != 0
                && !(addr.octets()[0] == 198 && matches!(addr.octets()[1], 18 | 19))
        }
        IpAddr::V6(addr) => !addr.is_unicast_link_local() && !addr.is_unique_local(),
    }
}

impl Destination {
    fn parse(uri: &Uri, tunnel: bool) -> Option<Self> {
        let auth = uri.authority()?;
        if auth.as_str().contains('@') {
            return None;
        }
        if tunnel {
            if uri.scheme().is_some() || uri.path_and_query().is_some() {
                return None;
            }
        } else if !matches!(uri.scheme_str(), Some("http" | "ws")) {
            return None;
        }
        let port = match auth.port_u16() {
            Some(p) if p != 0 => p,
            None if !tunnel && auth.as_str() == auth.host() => 80,
            _ => return None,
        };
        let host = match url::Host::parse(auth.host()).ok()? {
            url::Host::Domain(h) => {
                let h = crate::rules::domain(&h).ok()?;
                if h == "localhost" || h.ends_with(".localhost") {
                    return None;
                }
                h
            }
            url::Host::Ipv4(ip) if address_allowed(ip.into()) => ip.to_string(),
            url::Host::Ipv6(ip) if address_allowed(ip.into()) => ip.to_string(),
            _ => return None,
        };
        Some(Self { host, port })
    }

    async fn direct(&self) -> Result<TcpStream> {
        // Only the isolated debug worker maps reserved .test names to the
        // fixture's loopback. Release builds always use the OS resolver.
        #[cfg(debug_assertions)]
        if std::env::var_os("WINARTER_TEST_ROOT").is_some() && self.host.ends_with(".test") {
            return Ok(TcpStream::connect((Ipv4Addr::LOCALHOST, self.port)).await?);
        }
        let mut addresses: Vec<SocketAddr> = lookup_host((self.host.as_str(), self.port))
            .await?
            .filter(|a| address_allowed(a.ip()))
            .collect();
        ensure!(!addresses.is_empty(), "目标地址不适合独立直连");
        addresses.sort_by_key(SocketAddr::is_ipv6);
        // Resolve once. Never hand a validated hostname to a second resolver.
        for addr in addresses.into_iter().take(8) {
            if let Ok(Ok(stream)) = timeout(Duration::from_secs(4), TcpStream::connect(addr)).await
            {
                return Ok(stream);
            }
        }
        anyhow::bail!("目标连接失败")
    }
}

fn strip_hop(headers: &mut HeaderMap, websocket: bool) {
    let listed: Vec<_> = headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|s| s.split(','))
        .map(|s| s.trim().to_owned())
        .collect();
    for name in listed {
        if !(websocket && name.eq_ignore_ascii_case("upgrade")) {
            headers.remove(name);
        }
    }
    for key in [
        "connection",
        "proxy-authorization",
        "proxy-authenticate",
        "proxy-connection",
        "keep-alive",
        "te",
        "trailer",
        "transfer-encoding",
    ] {
        headers.remove(key);
    }
    if websocket {
        headers.insert(header::CONNECTION, HeaderValue::from_static("Upgrade"));
    } else {
        headers.remove(header::UPGRADE);
        headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
    }
}

async fn handle(
    mut req: Request<Incoming>,
    app: String,
    source: u16,
    hub: Hub,
    slot: Arc<tokio::sync::OwnedSemaphorePermit>,
) -> Result<Response<Body>> {
    let tunnel = req.method() == Method::CONNECT;
    let Some(dest) = Destination::parse(req.uri(), tunnel) else {
        return Ok(empty(StatusCode::FORBIDDEN));
    };
    let Some(current) = hub.current.read().unwrap().clone() else {
        return Ok(empty(StatusCode::SERVICE_UNAVAILABLE));
    };
    let target = match current.table.route(&app, &dest.host, dest.port) {
        Route::Deny => return Ok(empty(StatusCode::FORBIDDEN)),
        Route::Original => Some(""),
        Route::Proxy(group) => Some(group),
        Route::Direct => None,
        Route::Unconfigured if hub.offline.load(Ordering::Acquire) => None,
        Route::Unconfigured => return Ok(empty(StatusCode::SERVICE_UNAVAILABLE)),
    };
    let upstream = if let Some(group) = target {
        let Some(lane) = &current.lane else {
            return Ok(empty(StatusCode::SERVICE_UNAVAILABLE));
        };
        timeout(OPEN, lane.connect(group, &app, &dest.host, dest.port)).await??
    } else {
        timeout(OPEN, dest.direct()).await??
    };
    upstream.set_nodelay(true)?;
    let mut upstream = hub.traffic.track(
        upstream,
        Flow {
            app,
            // Like the core monitor, expose domain names only. A literal
            // destination IP must not end up in the optional site history.
            host: if dest.host.parse::<IpAddr>().is_ok() {
                String::new()
            } else {
                dest.host
            },
            source,
            dest: dest.port,
            direct: target.is_none(),
        },
    )?;
    let id = upstream.id;
    if tunnel {
        // CONNECT is opaque: never parse, intercept or terminate application TLS.
        let upgrade = hyper::upgrade::on(&mut req);
        let task = tokio::spawn(async move {
            let _slot = slot;
            if let Ok(client) = upgrade.await {
                let _ =
                    tokio::io::copy_bidirectional(&mut TokioIo::new(client), &mut upstream).await;
            }
        });
        hub.traffic.bind_task(id, task.abort_handle());
        return Ok(empty(StatusCode::OK));
    }
    let websocket = req.method() == Method::GET
        && req
            .headers()
            .get(header::UPGRADE)
            .is_some_and(|h| h.as_bytes().eq_ignore_ascii_case(b"websocket"));
    let original_upgrade = websocket.then(|| hyper::upgrade::on(&mut req));
    let authority = HeaderValue::from_str(req.uri().authority().unwrap().as_str())?;
    *req.uri_mut() = req
        .uri()
        .path_and_query()
        .map_or("/", |q| q.as_str())
        .parse()?;
    strip_hop(req.headers_mut(), websocket);
    req.headers_mut().insert(header::HOST, authority);
    let (mut tx, connection) = client::conn::http1::handshake(TokioIo::new(upstream)).await?;
    let task = tokio::spawn(async move {
        let _ = connection.with_upgrades().await;
    });
    hub.traffic.bind_task(id, task.abort_handle());
    let mut res = tx.send_request(req).await?;
    let upgraded = res.status() == StatusCode::SWITCHING_PROTOCOLS;
    if upgraded {
        let Some(client) = original_upgrade else {
            return Ok(empty(StatusCode::BAD_GATEWAY));
        };
        let server = hyper::upgrade::on(&mut res);
        let task = tokio::spawn(async move {
            let _slot = slot;
            if let (Ok(client), Ok(server)) = (client.await, server.await) {
                let _ = tokio::io::copy_bidirectional(
                    &mut TokioIo::new(client),
                    &mut TokioIo::new(server),
                )
                .await;
            }
        });
        hub.traffic.bind_task(id, task.abort_handle());
    }
    strip_hop(res.headers_mut(), upgraded);
    Ok(res.map(BodyExt::boxed_unsync))
}
