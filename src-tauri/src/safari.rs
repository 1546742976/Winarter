//! Safari has a sandboxed app extension, not a stdio host. Only this scoped
//! channel crosses that boundary. No desktop or Clash credentials are shared.
use crate::storage;
use aes_gcm::{
    aead::{Aead, AeadCore, KeyInit, OsRng, Payload},
    Aes256Gcm, Nonce,
};
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Default, Deserialize, Serialize)]
pub struct Pairing {
    pub port: u16,
    key: String,
    #[serde(skip)]
    recent: HashMap<[u8; 12], u64>,
}
fn now() -> Result<u64> {
    Ok(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())
}
impl Pairing {
    fn new(port: u16) -> Self {
        Self {
            port,
            key: STANDARD.encode(Aes256Gcm::generate_key(OsRng)),
            ..Self::default()
        }
    }
    pub fn change(&mut self, port: u16, on: bool) -> Result<Value> {
        let next = if on { Self::new(port) } else { Self::default() };
        storage::save("safari.json", &next)?;
        *self = next;
        Ok(if on {
            json!(format!("{}.{}", port, self.key))
        } else {
            Value::Null
        })
    }
    pub fn enabled(&self, port: u16) -> bool {
        port >= 1024 && port == self.port && !self.key.is_empty()
    }
    pub fn exchange(
        &mut self,
        body: &[u8],
        handle: impl FnOnce(Value) -> Result<Value>,
    ) -> Result<Vec<u8>> {
        let key = STANDARD.decode(&self.key)?;
        let cipher = Aes256Gcm::new_from_slice(&key).ok().context("请重新配对")?;
        let input = STANDARD.decode(body)?;
        ensure!(input.len() >= 28, "请求不完整");
        let id: [u8; 12] = input[..12].try_into()?;
        let bytes = cipher
            .decrypt(
                Nonce::from_slice(&id),
                Payload {
                    msg: &input[12..],
                    aad: b"Winarter Safari 1",
                },
            )
            .ok()
            .context("无效消息")?;
        let mut msg: Value = serde_json::from_slice(&bytes)?;
        let stamp = now()?;
        ensure!(
            msg["time"]
                .as_u64()
                .is_some_and(|x| stamp.abs_diff(x) <= 60),
            "请求已过期"
        );
        self.recent.retain(|_, t| t.abs_diff(stamp) <= 125);
        ensure!(
            self.recent.len() < 1024 && !self.recent.contains_key(&id),
            "重复请求"
        );
        self.recent.insert(id, stamp);
        let mut req = msg["message"].take();
        ensure!(req.is_object(), "无效请求");
        req["op"] = json!("extension");
        let browser = req["browser"].as_str().unwrap_or("safari");
        ensure!(
            browser == "safari" || browser.starts_with("safari:"),
            "无效浏览器"
        );
        let reply = match req["kind"].as_str() {
            Some("hello") => json!({"ok":true}),
            Some("get" | "set" | "remove" | "sync" | "open") => {
                handle(req).unwrap_or_else(|e| json!({"error":e.to_string()}))
            }
            _ => json!({"error":"不支持的操作"}),
        };
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let sealed = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: &serde_json::to_vec(&reply)?,
                    aad: &id,
                },
            )
            .ok()
            .context("通信失败")?;
        Ok(STANDARD
            .encode([nonce.as_slice(), sealed.as_slice()].concat())
            .into_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_message_stays_within_website_operations() {
        let mut pair = Pairing::new(48990);
        let cipher = Aes256Gcm::new_from_slice(&STANDARD.decode(&pair.key).unwrap()).unwrap();
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let body=serde_json::to_vec(&json!({"time":now().unwrap(),"message":{"kind":"get","browser":"safari:1","domain":"example.org"}})).unwrap();
        let encrypted = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: &body,
                    aad: b"Winarter Safari 1",
                },
            )
            .unwrap();
        let packet = STANDARD.encode([nonce.as_slice(), encrypted.as_slice()].concat());
        let out = pair
            .exchange(packet.as_bytes(), |req| {
                assert_eq!(req["op"], "extension");
                Ok(req["domain"].clone())
            })
            .unwrap();
        let data = STANDARD.decode(out).unwrap();
        let reply = cipher
            .decrypt(
                Nonce::from_slice(&data[..12]),
                Payload {
                    msg: &data[12..],
                    aad: &nonce,
                },
            )
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&reply).unwrap(),
            "example.org"
        );
    }
}
