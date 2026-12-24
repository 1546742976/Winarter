//! Debug workers with WINARTER_TEST_ROOT never access WinINet or HKCU.
//! The integration test supplies an isolated LAN switch and environment.
//! Detection, timeouts, persistence and the live Mihomo socket are real.
use super::{Desktop, Fields, Settings};
use crate::storage;
use anyhow::{ensure, Result};

const FILE: &str = "test-direct.json";
pub(super) struct Isolated;

impl Isolated {
    pub fn available() -> bool {
        storage::home().is_ok_and(|dir| dir.join(FILE).is_file())
    }
}

impl Desktop for Isolated {
    fn settings(&self, port: u16) -> Result<Settings> {
        let state: serde_json::Value = storage::load(FILE)?;
        if state["port"] != port {
            return Ok(Settings {
                managed_elsewhere: true,
                ..Default::default()
            });
        }
        Ok(serde_json::from_value(state["settings"].clone())?)
    }

    fn wants_proxy(&self) -> bool {
        true
    }

    fn redirect(&self, from: u16, to: u16, fields: Fields) -> Result<()> {
        let s = self.settings(from)?;
        ensure!(
            !s.managed_elsewhere
                && (fields == s.active
                    || (fields.lan == s.suspended.lan
                        && fields.vars == 0
                        && s.active == Fields::default())),
            "unexpected redirect"
        );
        storage::save(FILE, &serde_json::json!({"port":to,"settings":s}))
    }

    fn apply(&self, port: u16, fields: Fields, restore: bool) -> Result<()> {
        let mut s = self.settings(port)?;
        let (from, to) = if restore {
            (&mut s.suspended, &mut s.active)
        } else {
            (&mut s.active, &mut s.suspended)
        };
        ensure!(from.common(fields) == fields, "unexpected fixture change");
        if fields.lan != 0 {
            from.lan = 0;
            to.lan = fields.lan;
        }
        from.vars &= !fields.vars;
        to.vars |= fields.vars;
        storage::save(FILE, &serde_json::json!({"port":port, "settings":s}))
    }
}
