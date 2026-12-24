//! Only live socket metadata. Never record headers, URL paths or payloads.
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    io,
    pin::Pin,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc, Mutex,
    },
    task::{Context, Poll},
};
use tokio::{
    io::{AsyncRead, AsyncWrite, ReadBuf},
    net::TcpStream,
    task::AbortHandle,
};
use uuid::Uuid;

#[derive(Default)]
struct Counters([AtomicU64; 2]);
impl Counters {
    fn read(&self) -> [u64; 2] {
        self.0.each_ref().map(|counter| counter.load(Relaxed))
    }
}

pub(super) struct Flow {
    pub app: String,
    pub host: String,
    pub source: u16,
    pub dest: u16,
    pub direct: bool,
}
struct Entry {
    flow: Flow,
    upstream: u16,
    bytes: Arc<Counters>,
    cancel: Option<AbortHandle>,
}
#[derive(Default)]
pub(super) struct Traffic {
    rows: Mutex<HashMap<Uuid, Entry>>,
    totals: Counters,
}

impl Traffic {
    pub(super) fn track(self: &Arc<Self>, socket: TcpStream, flow: Flow) -> io::Result<Tracked> {
        let id = Uuid::new_v4();
        let bytes = Arc::new(Counters::default());
        let upstream = socket.local_addr()?.port();
        let direct = flow.direct;
        self.rows.lock().unwrap().insert(
            id,
            Entry {
                flow,
                upstream,
                bytes: bytes.clone(),
                cancel: None,
            },
        );
        Ok(Tracked {
            id,
            bytes,
            direct,
            socket,
            traffic: self.clone(),
        })
    }
    pub(super) fn bind_task(&self, id: Uuid, handle: AbortHandle) {
        if let Some(entry) = self.rows.lock().unwrap().get_mut(&id) {
            entry.cancel = Some(handle);
        }
    }
    pub(super) fn close(&self, id: Uuid) -> bool {
        let task = self
            .rows
            .lock()
            .unwrap()
            .get(&id)
            .and_then(|r| r.cancel.clone());
        if let Some(handle) = task {
            handle.abort();
            return true;
        }
        false
    }
    pub(super) fn merge(&self, conns: &mut Vec<Value>) -> [u64; 2] {
        let rows = self.rows.lock().unwrap();
        let mut peers = HashMap::new();
        for (id, r) in rows.iter() {
            let f = &r.flow;
            if !f.direct {
                peers.insert(r.upstream, f);
                continue;
            }
            let [download, upload] = r.bytes.read();
            conns.push(
                json!({"id":id.to_string(),"bypass":true,"network":"tcp","host":f.host,
                "app":f.app,"sourcePort":f.source,"destinationPort":f.dest,
                "chain":["DIRECT"],"rule":"Winarter","download":download,"upload":upload}),
            );
        }
        for row in conns.iter_mut().filter(|r| r["forwarded"] == true) {
            if let Some(f) = row["sourcePort"]
                .as_u64()
                .and_then(|p| peers.get(&(p as u16)))
            {
                row["app"] = json!(f.app);
                row["sourcePort"] = json!(f.source);
                row["host"] = json!(f.host);
            }
        }
        self.totals.read()
    }
}

pub(super) struct Tracked {
    pub id: Uuid,
    traffic: Arc<Traffic>,
    bytes: Arc<Counters>,
    direct: bool,
    socket: TcpStream,
}
impl Drop for Tracked {
    fn drop(&mut self) {
        self.traffic.rows.lock().unwrap().remove(&self.id);
    }
}
impl Tracked {
    fn count(&self, dir: usize, n: usize) {
        if self.direct {
            self.bytes.0[dir].fetch_add(n as u64, Relaxed);
            self.traffic.totals.0[dir].fetch_add(n as u64, Relaxed);
        }
    }
}
impl AsyncRead for Tracked {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        b: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = b.filled().len();
        let result = Pin::new(&mut self.socket).poll_read(cx, b);
        self.count(0, b.filled().len() - before);
        result
    }
}
impl AsyncWrite for Tracked {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        b: &[u8],
    ) -> Poll<io::Result<usize>> {
        let result = Pin::new(&mut self.socket).poll_write(cx, b);
        if let Poll::Ready(Ok(n)) = result {
            self.count(1, n);
        }
        result
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_shutdown(cx)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.socket).poll_flush(cx)
    }
}
