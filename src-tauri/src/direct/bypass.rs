//! Write-ahead ownership of just the addresses the user already pointed at
//! Verge. Existing LAN flags, proxy exclusions and other clients are untouched.
use super::{windows, Desktop, Fields, Input, Lease, Probe, Settings, FILE as RECOVERY};
use crate::{
    gateway::{Hub, Service},
    storage,
};
use anyhow::{ensure, Result};
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

const FILE: &str = "bypass-lease.json";

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
struct Switch {
    original: u16,
    local: u16,
    fields: Fields,
    // A clean exit restored the original addresses. Remember only the
    // verified subset so startup can work in either client order.
    #[serde(default)]
    parked: bool,
}
impl Switch {
    fn read() -> Result<Self> {
        let s: Self = storage::load(FILE)?;
        ensure!(
            s == Self::default()
                || (s.original != 0
                    && s.local != 0
                    && s.original != s.local
                    && matches!(s.fields.lan, 0 | 3 | 11)
                    && s.fields.vars <= 31),
            "直连端口记录异常"
        );
        Ok(s)
    }
    fn ours(self, now: Settings) -> Fields {
        Fields {
            lan: if self.fields.lan != 0 && (now.active.lan != 0 || now.suspended.lan != 0) {
                self.fields.lan
            } else {
                0
            },
            vars: self.fields.vars & now.active.vars,
        }
    }
    fn restore(self, desktop: &dyn Desktop, pause: bool) -> Result<()> {
        if self == Self::default() {
            return Ok(());
        }
        if self.parked {
            return storage::save(FILE, &Self::default());
        }
        let old = desktop.settings(self.local)?;
        let ours = self.ours(old);
        if ours != Fields::default() {
            // Never point an enabled setting at a different application that
            // took over the original port. Suspend first, then put back just
            // the disabled LAN address. Variables stay empty until verified.
            let occupied = windows::foreign_listener(self.original);
            if occupied {
                let active = old.active.common(ours);
                storage::save(
                    RECOVERY,
                    &Lease {
                        port: self.original,
                        fields: active,
                        suspended: true,
                    },
                )?;
                desktop.apply(self.local, active, false)?;
                if ours.lan != 0 {
                    desktop.redirect(
                        self.local,
                        self.original,
                        Fields {
                            lan: ours.lan,
                            vars: 0,
                        },
                    )?;
                }
            } else {
                desktop.redirect(self.local, self.original, ours)?;
            }
            let remaining = self.ours(desktop.settings(self.local)?);
            ensure!(remaining == Fields::default(), "尚有独立直连地址未恢复");
            if pause && !occupied {
                // Bridge back to the existing keepDirect journal if the
                // feature is disabled while the verified core is stopped.
                let active = desktop.settings(self.original)?.active.common(ours);
                if active != Fields::default() {
                    storage::save(
                        RECOVERY,
                        &Lease {
                            port: self.original,
                            fields: active,
                            suspended: true,
                        },
                    )?;
                    desktop.apply(self.original, active, false)?;
                }
            }
        }
        storage::save(FILE, &Self::default())
    }
}

pub(super) fn cleanup(desktop: &dyn Desktop) -> Result<()> {
    Switch::read()?.restore(desktop, false)
}

pub(super) fn park(desktop: &dyn Desktop) -> Result<()> {
    let saved = Switch::read()?;
    if saved.local == 0 || saved.parked {
        return Ok(());
    }
    let fields = saved.ours(desktop.settings(saved.local)?);
    saved.restore(desktop, false)?;
    if fields != Fields::default() {
        storage::save(
            FILE,
            &Switch {
                parked: true,
                fields,
                ..saved
            },
        )?;
    }
    Ok(())
}

// A desktop that started before opt-in still has the old mixed port in
// its environment. Only update variables already redirected in this user
// profile, and never override a custom per-process proxy.
pub(super) fn launch_overrides(desktop: &dyn Desktop) -> Result<Vec<(&'static str, String)>> {
    let switch = Switch::read()?;
    if switch.local == 0 || switch.parked {
        return Ok(vec![]);
    }
    let mask = switch.ours(desktop.settings(switch.local)?).vars;
    let before = windows::proxy_url(switch.original);
    let after = windows::proxy_url(switch.local);
    Ok(windows::KEYS
        .into_iter()
        .enumerate()
        .filter(|(i, name)| mask & (1 << i) != 0 && std::env::var(name).as_ref() == Ok(&before))
        .map(|(_, name)| (name, after.clone()))
        .collect())
}

#[derive(Default)]
pub(super) struct Manager {
    service: Service,
    offline: Option<Instant>,
    last: Option<Input>,
}
impl Manager {
    pub fn poll(
        &mut self,
        input: Input,
        desktop: &dyn Desktop,
        hub: &Hub,
        current: &impl Fn() -> bool,
    ) -> Result<(u16, String)> {
        let mut saved = Switch::read()?;
        let changed = self.last != Some(input);
        self.last = Some(input);
        if !input.bypass {
            if saved.local != 0 && current() {
                saved.restore(
                    desktop,
                    input.enabled
                        && !input.online
                        && windows::probe(saved.original, false) == Probe::Refused,
                )?;
            }
            self.service.stop();
            self.offline = None;
            hub.confirm_offline(false);
            return Ok((0, String::new()));
        }
        if saved.local == 0 || saved.parked {
            let original = if input.online {
                input.port
            } else {
                saved.original
            };
            let ready = if input.online {
                input.applied && windows::probe(input.port, true) == Probe::Verified
            } else {
                saved.parked
                    && (input.port == 0 || input.port == saved.original)
                    && windows::probe(saved.original, false) == Probe::Refused
            };
            if !ready || !current() {
                return Ok((0, "等待确认 Clash 内核和规则".into()));
            }
            let settings = desktop.settings(original)?;
            let fields = if input.online {
                settings.active
            } else {
                settings.active.common(saved.fields)
            };
            if settings.managed_elsewhere || fields == Fields::default() {
                return Ok((
                    0,
                    "未接管 · 系统代理未指向当前 Clash，或由其他程序管理".into(),
                ));
            }
            let local = if saved.parked && saved.local != original {
                self.service
                    .start(saved.local, hub.clone())
                    .or_else(|_| self.service.start(0, hub.clone()))?
            } else {
                self.service.start(0, hub.clone())?
            };
            saved = Switch {
                local,
                original,
                fields,
                parked: false,
            };
            if !input.online {
                hub.confirm_offline(true);
                self.offline = Some(Instant::now());
            }
            if !current() {
                return Ok((0, String::new()));
            }
            storage::save(FILE, &saved)?;
            // A partially completed write is also recoverable. On failure,
            // restore only addresses that actually changed.
            if let Err(e) = desktop.redirect(saved.original, local, saved.fields) {
                saved.restore(desktop, false)?;
                self.service.stop();
                return Err(e);
            }
        }
        // On a worker restart, reclaim the same endpoint before applying any
        // other changes. Never substitute an arbitrary existing listener.
        if let Err(e) = self.service.start(saved.local, hub.clone()) {
            if current() {
                saved.restore(desktop, false)?;
            }
            return Err(e);
        }
        if input.online {
            self.offline = None;
            hub.confirm_offline(false);
        } else if input.enabled
            && self
                .offline
                .is_none_or(|t| t.elapsed() > Duration::from_secs(12))
        {
            let refused = windows::probe(saved.original, false) == Probe::Refused;
            if current() {
                hub.confirm_offline(refused);
            }
            self.offline = Some(Instant::now());
        }
        let mut now = desktop.settings(saved.local)?;
        if input.online && input.applied && input.port != saved.original {
            // A deliberate change to another core port requires a fresh
            // verified match. Do not adopt new settings as part of rollback.
            return Ok((saved.local, "Clash 端口已变更，请重新开启独立直连".into()));
        }
        if input.online
            && input.applied
            && (changed || saved.fields.common(now.active) != saved.fields)
        {
            // Verge may reassert its proxy on start. Only re-assume the
            // original verified endpoint and never turn a disabled proxy on.
            let reset = desktop.settings(saved.original)?;
            let fields = reset.active.common(saved.fields);
            if !reset.managed_elsewhere
                && fields != Fields::default()
                && windows::probe(saved.original, true) == Probe::Verified
                && current()
            {
                desktop.redirect(saved.original, saved.local, fields)?;
                now = desktop.settings(saved.local)?;
            }
        }
        let active = now.active.common(saved.fields);
        let status = if active == Fields::default() {
            "设置已由外部更改 · 已有连接继续传输".into()
        } else {
            format!(
                "{} · {}",
                if input.online && input.applied {
                    "独立直连已就绪"
                } else {
                    "独立直连运行中，代理暂不可用"
                },
                active.description()
            )
        };
        Ok((saved.local, status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rollback_only_touches_the_original_subset_still_pointing_to_us() {
        let s = Switch {
            original: 7897,
            local: 28791,
            parked: false,
            fields: Fields {
                lan: 3,
                vars: 0b10101,
            },
        };
        let edited = Settings {
            active: Fields {
                lan: 0,
                vars: 0b11011,
            },
            managed_elsewhere: true,
            ..Default::default()
        };
        assert_eq!(
            s.ours(edited),
            Fields {
                lan: 0,
                vars: 0b10001
            }
        );
        let off = Settings {
            suspended: Fields {
                lan: 3,
                vars: 0b11111,
            },
            ..Default::default()
        };
        assert_eq!(s.ours(off), Fields { lan: 3, vars: 0 });
    }
}
