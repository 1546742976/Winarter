//! Bind a route to the real client of this TCP connection. Never trust a
//! request header, an executable basename supplied by a client, or a port alone.
use crate::sockets::Snapshot;
use anyhow::{ensure, Context, Result};
use std::{net::SocketAddr, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Security::{EqualSid, GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER},
    System::{
        RemoteDesktop::ProcessIdToSessionId,
        Threading::{
            GetCurrentProcess, GetCurrentProcessId, OpenProcess, OpenProcessToken,
            QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
};

struct Handle(HANDLE);
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: only successfully opened, owned handles are wrapped.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

fn token(process: HANDLE) -> Result<Vec<usize>> {
    let mut h = null_mut();
    let mut needed = 0;
    // SAFETY: caller keeps the process open; the first call queries the
    // byte count, the second fills a pointer-aligned live allocation.
    unsafe {
        ensure!(
            OpenProcessToken(process, TOKEN_QUERY, &mut h) != 0,
            "无法确认应用用户"
        );
        let h = Handle(h);
        GetTokenInformation(h.0, TokenUser, null_mut(), 0, &mut needed);
        ensure!(
            (size_of::<TOKEN_USER>() as u32..=65536).contains(&needed),
            "用户标识无效"
        );
        let mut data = vec![0usize; (needed as usize).div_ceil(size_of::<usize>())];
        ensure!(
            GetTokenInformation(
                h.0,
                TokenUser,
                data.as_mut_ptr().cast(),
                needed,
                &mut needed
            ) != 0,
            "无法读取应用用户"
        );
        Ok(data)
    }
}

pub(super) fn peer(local: SocketAddr, remote: SocketAddr) -> Result<u32> {
    let mut owners = Snapshot::read(false)
        .tcp
        .into_iter()
        .filter(|r| r.local == remote && r.peer == Some(local));
    let first = owners.next().context("连接已改变")?;
    ensure!(
        first.pid != 0 && owners.all(|r| r.pid == first.pid),
        "连接应用不唯一"
    );
    Ok(first.pid)
}

pub(super) fn application(local: SocketAddr, remote: SocketAddr) -> Result<String> {
    ensure!(
        local.ip().is_loopback() && remote.ip().is_loopback(),
        "只接受本机应用"
    );
    let pid = peer(local, remote)?;
    let (mut own, mut other) = (0, 0);
    // SAFETY: the PID comes from the IP Helper table. Token buffers outlive
    // both SID pointers. No process memory or command line is inspected.
    unsafe {
        let current = GetCurrentProcessId();
        ensure!(
            pid != current
                && ProcessIdToSessionId(current, &mut own) != 0
                && ProcessIdToSessionId(pid, &mut other) != 0
                && own == other,
            "不是当前会话的应用"
        );
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        ensure!(!process.is_null(), "无法确认应用");
        let process = Handle(process);
        let user = token(GetCurrentProcess())?;
        let client = token(process.0)?;
        let a = (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        let b = (*client.as_ptr().cast::<TOKEN_USER>()).User.Sid;
        ensure!(EqualSid(a, b) != 0, "应用属于其他用户");
        let mut path = vec![0u16; 32768];
        let mut len = path.len() as u32;
        ensure!(
            QueryFullProcessImageNameW(process.0, 0, path.as_mut_ptr(), &mut len) != 0 && len > 0,
            "无法确认应用路径"
        );
        ensure!(peer(local, remote)? == pid, "连接应用已更换");
        Ok(String::from_utf16(&path[..len as usize])?)
    }
}
