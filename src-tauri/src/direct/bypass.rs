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
    fn keep_verified(self, input: Input) -> bool {
        input.enabled && self.original != 0 && (input.port == 0 || input.port == self.original)
    }

    // TUN can be enabled in the same poll that discovers an external edit.
    // The normal monitor cannot establish a new lease while applied=false.
    // Carry across only the fields previously verified by this switch which
    // still point at our endpoint. This arms the monitor; it does not pause
    // the proxy. A real outage still requires repeated connection refusals.
    fn handoff(self, prior: Lease, now: Settings) -> Option<Lease> {
        let active = now.active.common(self.fields);
        if now.managed_elsewhere || active == Fields::default() {
            return None;
        }
        if prior.suspended {
            // A different port's paused variables are not ours to replace.
            return (prior.port == self.original).then(|| prior.bridge(self.original, active));
        }
        let fields = if prior.port == self.original {
            prior.fields.union(active)
        } else {
            active
        };
        Some(Lease {
            port: self.original,
            fields,
            ..Default::default()
        })
    }

    fn restore(self, desktop: &dyn Desktop, monitor: bool) -> Result<()> {
        if self == Self::default() {
            return Ok(());
        }
        let old = if self.parked {
            Settings::default()
        } else {
            desktop.settings(self.local)?
        };
        let ours = self.ours(old);
        if ours != Fields::default() {
            // Never point an enabled setting at a different application that
            // took over the original port. Suspend first, then put back just
            // the disabled LAN address. Variables stay empty until verified.
            let occupied = windows::foreign_listener(self.original);
            let active = old.active.common(ours);
            // Journal before changing the first address. If switching back
            // to a stopped core, the normal monitor will reconfirm refusal
            // over the full grace period before pausing any eligible values.
            let hold = if occupied {
                Some(Lease::load()?.bridge(self.original, active))
            } else if monitor {
                self.handoff(Lease::load()?, old)
            } else {
                None
            };
            if let Some(hold) = hold {
                storage::save(RECOVERY, &hold)?;
            }
            if occupied {
                ensure!(
                    ours.lan == 0 || old.active.lan == active.lan,
                    "系统代理已被修改"
                );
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
            if let Some(hold) = hold {
                let now = desktop.settings(self.original)?;
                let checked = if hold.suspended {
                    hold.release(now)
                } else {
                    Lease {
                        fields: hold.fields.common(now.active),
                        ..hold
                    }
                };
                storage::save(RECOVERY, &checked)?;
            }
        } else if monitor {
            // A clean exit or Verge itself may have restored the address
            // before this poll. Retain only the recorded subset.
            if let Some(hold) = self.handoff(Lease::load()?, desktop.settings(self.original)?) {
                storage::save(RECOVERY, &hold)?;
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
                saved.restore(desktop, saved.keep_verified(input))?;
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
    fn tun_pause_preserves_only_verified_fields_until_a_real_outage() {
        use super::super::{Monitor, Step, GRACE};
        let switch = Switch {
            original: 7897,
            local: 28791,
            fields: Fields {
                lan: 3,
                vars: 0b10101,
            },
            parked: false,
        };
        let mut input = Input {
            enabled: true,
            bypass: false,
            online: true,
            applied: false,
            port: 7897,
        };
        assert!(switch.keep_verified(input));
        let now = Settings {
            active: Fields {
                lan: 3,
                vars: 0b11100,
            },
            ..Default::default()
        };
        let lease = switch.handoff(Lease::default(), now).unwrap();
        assert_eq!(
            lease.fields,
            Fields {
                lan: 3,
                vars: 0b10100
            }
        );
        assert_eq!(lease.port, switch.original);
        assert!(!lease.suspended);
        let mut monitor = Monitor::default();
        let at = Instant::now();
        assert_eq!(monitor.step(input, lease, Probe::Verified, at), Step::Wait);
        input.online = false;
        assert_eq!(monitor.step(input, lease, Probe::Unknown, at), Step::Wait);
        assert_eq!(monitor.step(input, lease, Probe::Refused, at), Step::Wait);
        assert_eq!(
            monitor.step(input, lease, Probe::Refused, at + GRACE),
            Step::Release
        );
        let changed = Settings {
            active: Fields {
                lan: 0,
                vars: 0b11011,
            },
            ..Default::default()
        };
        let eligible = lease.release(changed);
        assert_eq!(
            eligible.remaining(),
            Fields {
                lan: 0,
                vars: 0b10000
            }
        );
        assert!(!switch.keep_verified(Input {
            enabled: false,
            ..input
        }));
        assert!(!switch.keep_verified(Input {
            port: 7898,
            ..input
        }));
        assert!(switch
            .handoff(Lease::default(), Settings::default())
            .is_none());
        assert!(switch
            .handoff(
                Lease::default(),
                Settings {
                    managed_elsewhere: true,
                    ..now
                }
            )
            .is_none());
        assert!(switch
            .handoff(Lease::planned(7898, now.active), now)
            .is_none());
        assert_eq!(
            Switch {
                parked: true,
                ..switch
            }
            .handoff(Lease::default(), now),
            Some(lease)
        );
    }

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
