//! A private, authenticated SOCKS listener in the live core only. Once
//! Winarter is the TCP client, Mihomo cannot infer the original process.
//! Carry the already-resolved action explicitly instead of re-matching it
//! against winarter.exe. An ordinary PASS starts at the subscription rules.
use super::owner::peer;
use super::profile::Profile;
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    io::{Read, Write},
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::atomic::{AtomicU32, Ordering},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

const KEY: &str = "winarter-forward-v1";
const LOCAL: Ipv4Addr = Ipv4Addr::LOCALHOST;
pub(crate) struct Lane {
    address: SocketAddr,
    logins: BTreeMap<String, String>,
    profile: Profile,
    password: String,
    pid: AtomicU32,
}

pub(super) fn nonce() -> String {
    Uuid::new_v4().simple().to_string()
}
impl Lane {
    pub(crate) fn new(lines: &[String], base: &Value) -> Result<Self> {
        let address = TcpListener::bind((LOCAL, 0))?.local_addr()?;
        let mut logins = BTreeMap::new();
        for row in lines {
            let (_, action) = row.rsplit_once(',').context("代理策略格式无效")?;
            if !matches!(action, "DIRECT" | "REJECT" | "PASS") {
                logins.entry(action.to_owned()).or_insert_with(nonce);
            }
        }
        Ok(Self {
            address,
            logins,
            profile: Profile::new(base)?,
            password: nonce(),
            pid: AtomicU32::new(0),
        })
    }

    pub(crate) fn decorate(&self, cfg: &mut Value) -> Result<()> {
        ensure!(cfg["sub-rules"].get(KEY).is_none(), "已有同名转发规则");
        if cfg["sub-rules"].is_null() {
            cfg["sub-rules"] = json!({});
        }
        ensure!(cfg["sub-rules"].is_object(), "无法加载转发规则");
        if cfg["listeners"].is_null() {
            cfg["listeners"] = json!([]);
        }
        let ports = cfg["listeners"]
            .as_array_mut()
            .context("自定义入站配置无效")?;
        ensure!(!ports.iter().any(|l| l["name"] == KEY), "已有同名转发端口");
        let mut users = vec![];
        let mut rules = vec![];
        for (target, id) in &self.logins {
            users.push(json!({"username":id,"password":self.password}));
            rules.push(json!(format!("IN-USER,{id},{target}")));
        }
        for id in self.profile.accounts() {
            users.push(json!({"username":id,"password":self.password}));
        }
        // A removed or invalid login must never drop into a direct route.
        let pass = self.profile.accounts().join("/");
        rules.push(json!(format!("NOT,((IN-USER,{pass})),REJECT")));
        rules.extend_from_slice(&self.profile.rules);
        ports.push(json!({"name":KEY,"type":"socks","listen":"127.0.0.1",
            "port":self.address.port(),"udp":false,"users":users,"rule":KEY}));
        cfg["sub-rules"][KEY] = Value::Array(rules);
        for (name, child) in &self.profile.children {
            ensure!(
                cfg["sub-rules"].get(name).is_none(),
                "独立转发子规则名称冲突"
            );
            cfg["sub-rules"][name] = Value::Array(child.clone());
        }
        Ok(())
    }

    fn auth(&self, target: &str, app: &str) -> Result<Vec<u8>> {
        let user = if target.is_empty() {
            self.profile.login(app)
        } else {
            self.logins.get(target).context("代理策略已变动")?
        };
        let mut data = vec![1, user.len() as u8];
        data.extend_from_slice(user.as_bytes());
        data.push(self.password.len() as u8);
        data.extend_from_slice(self.password.as_bytes());
        Ok(data)
    }

    // Only send credentials to a connection held by the same verified
    // core as the mixed port, including after subscription reloads.
    pub(crate) fn verify(&self, mixed: u16) -> Result<()> {
        let pid = crate::direct::core_owner(mixed).context("无法确认 Clash 进程")?;
        let timeout = Duration::from_millis(750);
        let mut s =
            TcpStream::connect_timeout(&self.address, timeout).context("未找到内核转发端口")?;
        s.set_read_timeout(Some(timeout))?;
        s.set_write_timeout(Some(timeout))?;
        ensure!(
            peer(s.local_addr()?, self.address)? == pid,
            "转发端口不属于 Clash"
        );
        let mut reply = [0u8; 2];
        s.write_all(&[5, 1, 2])?;
        s.read_exact(&mut reply)?;
        ensure!(reply == [5, 2], "内核不支持专用转发认证");
        s.write_all(&self.auth("", "")?)?;
        s.read_exact(&mut reply)?;
        ensure!(reply == [1, 0], "内核转发认证失败");
        self.pid.store(pid, Ordering::Release);
        Ok(())
    }

    pub(super) async fn connect(
        &self,
        target: &str,
        app: &str,
        host: &str,
        port: u16,
    ) -> Result<tokio::net::TcpStream> {
        let mut s = tokio::net::TcpStream::connect(self.address).await?;
        let local = s.local_addr()?;
        let remote = self.address;
        let owner = tokio::task::spawn_blocking(move || peer(local, remote)).await??;
        ensure!(owner == self.pid.load(Ordering::Acquire), "内核已更换");
        s.set_nodelay(true)?;
        let mut reply = [0u8; 2];
        s.write_all(&[5, 1, 2]).await?;
        s.read_exact(&mut reply).await?;
        ensure!(reply == [5, 2], "认证方法错误");
        s.write_all(&self.auth(target, app)?).await?;
        s.read_exact(&mut reply).await?;
        ensure!(reply == [1, 0], "内核拒绝转发");
        let mut message = vec![5, 1, 0];
        match host.parse::<IpAddr>() {
            Ok(IpAddr::V4(ip)) => {
                message.push(1);
                message.extend(ip.octets());
            }
            Ok(IpAddr::V6(ip)) => {
                message.push(4);
                message.extend(ip.octets());
            }
            Err(_) => {
                message.extend([3, u8::try_from(host.len())?]);
                message.extend(host.as_bytes());
            }
        }
        message.extend(port.to_be_bytes());
        s.write_all(&message).await?;
        let mut result = [0u8; 4];
        s.read_exact(&mut result).await?;
        ensure!(result[..3] == [5, 0, 0], "代理连接失败");
        let size = match result[3] {
            1 => 4,
            4 => 16,
            3 => s.read_u8().await? as usize,
            _ => anyhow::bail!("代理地址格式错误"),
        };
        s.read_exact(&mut [0u8; 257][..size + 2]).await?;
        Ok(s)
    }
}
