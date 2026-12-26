//! Recover stale, previously verified local proxy settings for this user.
//! The accelerator is deliberately not an input: starting/stopping a game,
//! a launcher or its driver must never switch the user's network.
use crate::{engine::Engine, storage};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

mod bypass;
#[cfg(debug_assertions)]
mod fixture;
mod windows;
pub(crate) use windows::core_owner;

const FILE: &str = "direct-lease.json";
const GRACE: Duration = Duration::from_secs(3);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Input {
    pub enabled: bool,
    pub bypass: bool,
    pub online: bool,
    pub applied: bool,
    pub port: u16,
}

// A bit for each of five fixed variable names and the original LAN flags.
// No environment values, proxy URLs, process paths or browsing history.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Fields {
    lan: u32,
    vars: u8,
}

impl Fields {
    fn union(self, other: Self) -> Self {
        Self {
            lan: if other.lan != 0 { other.lan } else { self.lan },
            vars: self.vars | other.vars,
        }
    }

    fn common(self, other: Self) -> Self {
        Self {
            lan: if self.lan == other.lan { self.lan } else { 0 },
            vars: self.vars & other.vars,
        }
    }

    fn description(self) -> String {
        let count = self.vars.count_ones();
        match (self.lan != 0, count) {
            (true, 0) => "系统代理".into(),
            (true, n) => format!("系统代理和 {n} 个代理变量"),
            (false, 0) => "无残留设置".into(),
            (false, n) => format!("{n} 个代理变量"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize)]
struct Settings {
    active: Fields,
    #[serde(default)]
    managed_elsewhere: bool,
    // Only an existing empty REG_SZ or the corresponding disabled LAN flags
    // can be restored. A missing value is a user edit, not an empty value.
    suspended: Fields,
}

trait Desktop {
    fn settings(&self, port: u16) -> Result<Settings>;
    fn apply(&self, port: u16, fields: Fields, restore: bool) -> Result<()>;
    fn redirect(&self, from: u16, to: u16, fields: Fields) -> Result<()>;
    fn wants_proxy(&self) -> bool;
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Lease {
    port: u16,
    fields: Fields,
    suspended: bool,
    // Missing in <=0.1.11, which wrote suspended=true *before* applying the
    // change. Reconcile that ambiguous state once. An explicit empty mask
    // means every mutation was confirmed; a later user edit must then win.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pending: Option<Fields>,
}

impl Lease {
    fn load() -> Result<Self> {
        let lease: Self = storage::load(FILE)?;
        anyhow::ensure!(
            lease == Self::default()
                || (lease.port > 0
                    && matches!(lease.fields.lan, 0 | 3 | 11)
                    && lease.fields.vars <= 31
                    && lease
                        .pending
                        .is_none_or(|p| { lease.suspended && p.common(lease.fields) == p })),
            "直连记录格式错误"
        );
        Ok(lease)
    }

    fn relinquish(self, desktop: &dyn Desktop) -> Result<()> {
        if self == Self::default() {
            return Ok(());
        }
        if self.suspended {
            // Explicit opt-out or uninstall. Give back our empty variables
            // only. Never switch a dead LAN proxy back on.
            let mut back = self.restore(self.port, desktop.settings(self.port)?);
            back.lan = 0;
            if back.vars != 0 && !windows::foreign_listener(self.port) {
                desktop.apply(self.port, back, true)?;
            }
        }
        storage::save(FILE, &Self::default())
    }

    fn status(self) -> String {
        if self.remaining() != Fields::default() {
            "代理暂停尚未完成，正在重新核对原端口".into()
        } else if self.fields == Fields::default() {
            "未发现需要停用的 Clash 代理".into()
        } else {
            format!("已暂时停用{}", self.fields.description())
        }
    }

    fn planned(port: u16, fields: Fields) -> Self {
        Self {
            port,
            fields,
            suspended: true,
            pending: Some(fields),
        }
    }

    fn bridge(self, port: u16, active: Fields) -> Self {
        // A redirect interrupted halfway may already have moved or suspended
        // some fields. A retry can only see the ones still on the local port.
        if self.port == port && self.suspended {
            Self {
                fields: self.fields.union(active),
                pending: Some(self.remaining().union(active)),
                ..self
            }
        } else {
            Self::planned(port, active)
        }
    }

    fn remaining(self) -> Fields {
        if self.suspended {
            self.pending.unwrap_or(self.fields)
        } else {
            Fields::default()
        }
    }

    fn release(self, now: Settings) -> Self {
        if !self.suspended {
            return Self::planned(self.port, self.fields.common(now.active));
        }
        // Only keep previously owned bits. Missing, repointed or manually
        // re-enabled values must never be claimed by a later retry.
        let paused = self.fields.common(now.suspended);
        let pending = self.remaining().common(now.active);
        Self {
            fields: paused.union(pending),
            pending: Some(pending),
            ..self
        }
    }

    fn pause(self, desktop: &dyn Desktop, save: impl Fn(&Self) -> Result<()>) -> Result<Self> {
        save(&self)?;
        let pending = self.remaining();
        if pending == Fields::default() {
            return Ok(self);
        }
        let result = desktop.apply(self.port, pending, false);
        // A partial failure must keep the remaining bits armed even when
        // the API reports an error or the worker exits during the readback.
        let after = self.release(desktop.settings(self.port)?);
        save(&after)?;
        result?;
        Ok(after)
    }

    fn restore(self, port: u16, now: Settings) -> Fields {
        if !self.suspended || port != self.port {
            return Fields::default();
        }
        self.fields.common(now.suspended)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Probe {
    Verified,
    Refused,
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Wait,
    Live,
    Release,
}

#[derive(Default)]
struct Monitor {
    refused: Option<Instant>,
    last_check: Option<(Input, Instant)>,
}

impl Monitor {
    fn step(&mut self, input: Input, lease: Lease, probe: Probe, now: Instant) -> Step {
        if input.enabled
            && !input.online
            && probe == Probe::Refused
            && lease.port != 0
            && (!lease.suspended || lease.remaining() != Fields::default())
            && (input.port == 0 || input.port == lease.port)
        {
            let start = *self.refused.get_or_insert(now);
            if now.duration_since(start) >= GRACE {
                return Step::Release;
            }
            return Step::Wait;
        }
        self.refused = None;
        if input.enabled
            && input.online
            && input.applied
            && input.port != 0
            && probe == Probe::Verified
        {
            return Step::Live;
        }
        Step::Wait
    }

    fn poll(
        &mut self,
        input: Input,
        desktop: &dyn Desktop,
        current: impl Fn() -> bool,
    ) -> Result<Option<String>> {
        let now = Instant::now();
        if self.last_check.is_some_and(|(last, at)| {
            last == input
                && (!input.enabled
                    || (input.online && now.duration_since(at) < Duration::from_secs(12)))
        }) {
            return Ok(None);
        }
        self.last_check = Some((input, now));
        let mut prior = Lease::load()?;
        if !input.enabled {
            self.refused = None;
            if current() {
                prior.relinquish(desktop)?;
            }
            return Ok(Some(String::new()));
        }
        let port = if input.online { input.port } else { prior.port };
        if !input.online && prior.suspended {
            let settings = desktop.settings(port)?;
            let checked = prior.release(settings);
            if !current() {
                self.refused = None;
                self.last_check = None;
                return Ok(None);
            }
            if checked != prior {
                storage::save(FILE, &checked)?;
                prior = checked;
            }
            if settings.managed_elsewhere || prior.remaining() == Fields::default() {
                self.refused = None;
                return Ok(Some(if settings.managed_elsewhere {
                    "其他代理正在管理网络，保留当前设置".into()
                } else {
                    prior.status()
                }));
            }
        }
        let probe = windows::probe(port, input.online);
        if !current() {
            self.refused = None;
            self.last_check = None;
            return Ok(None);
        }
        match self.step(input, prior, probe, now) {
            Step::Wait => Ok(Some("等待确认 Clash 端口，保留当前设置".into())),
            Step::Release => {
                let now = desktop.settings(port)?;
                if now.managed_elsewhere {
                    return Ok(Some("其他代理正在管理网络，保留当前设置".into()));
                }
                let hold = prior.release(now);
                if !current() {
                    return Ok(None);
                }
                let hold = hold.pause(desktop, |record| storage::save(FILE, record))?;
                Ok(Some(hold.status()))
            }
            Step::Live => {
                let mut now = desktop.settings(port)?;
                if now.managed_elsewhere {
                    return Ok(Some("其他代理正在管理网络，保留当前设置".into()));
                }
                if prior.suspended
                    && prior.port != port
                    && prior.fields.vars & now.suspended.vars != 0
                {
                    // Do not forget the user's paused values or silently move
                    // them to a different endpoint after a port change.
                    return Ok(Some("Clash 端口已改变，原代理变量仍暂停".into()));
                }
                let mut back = prior.restore(port, now);
                if back.lan != 0 && !desktop.wants_proxy() {
                    back.lan = 0;
                }
                if back != Fields::default() {
                    if !current() {
                        return Ok(None);
                    }
                    desktop.apply(port, back, true)?;
                    now = desktop.settings(port)?;
                    anyhow::ensure!(now.active.common(back) == back, "代理恢复未确认");
                }
                let next = Lease {
                    port,
                    fields: now.active,
                    suspended: false,
                    pending: None,
                };
                if next != prior && current() {
                    storage::save(FILE, &next)?;
                }
                Ok(Some(format!("直连保护待命 · {}", now.active.description())))
            }
        }
    }
}

pub(crate) fn cleanup() -> Result<()> {
    #[cfg(debug_assertions)]
    if std::env::var_os("WINARTER_TEST_ROOT").is_some() {
        return Ok(());
    }
    bypass::cleanup(&windows::User)?;
    Lease::load()?.relinquish(&windows::User)
}

// An already-open Winarter window still has its original environment.
// Do not pass stale entries on to a newly launched accelerator.
pub(crate) fn stale_launch_vars() -> Vec<&'static str> {
    let Ok(lease) = Lease::load() else {
        return vec![];
    };
    if !lease.suspended || lease.fields.vars == 0 {
        return vec![];
    }
    let Ok(settings) = windows::User.settings(lease.port) else {
        return vec![];
    };
    let mask = lease.restore(lease.port, settings).vars;
    let url = windows::proxy_url(lease.port);
    windows::KEYS
        .into_iter()
        .enumerate()
        .filter_map(|(i, name)| {
            (mask & (1 << i) != 0 && std::env::var(name).as_ref() == Ok(&url)).then_some(name)
        })
        .collect()
}

pub(crate) fn launch_overrides() -> Vec<(&'static str, String)> {
    bypass::launch_overrides(&windows::User).unwrap_or_default()
}

// Registry notifications and slow loopback probes must not delay WFP
// heartbeats, browser protection or game detection.
pub(crate) fn watch(engine: Arc<Mutex<Engine>>, done: Arc<AtomicBool>) {
    let desktop: &dyn Desktop = &windows::User;
    #[cfg(debug_assertions)]
    let desktop: &dyn Desktop = if std::env::var_os("WINARTER_TEST_ROOT").is_some() {
        if !fixture::Isolated::available() {
            return;
        }
        &fixture::Isolated
    } else {
        desktop
    };
    let mut monitor = Monitor::default();
    let mut gateway = bypass::Manager::default();
    let Ok(hub) = engine.lock().map(|e| e.gateway.clone()) else {
        return;
    };
    let mut was_bypass = false;
    while !done.load(Ordering::Relaxed) {
        let Ok(input) = engine.lock().map(|e| e.direct_input()) else {
            return;
        };
        let current = || {
            engine
                .lock()
                .is_ok_and(|e| !e.exiting && e.direct_input() == input)
        };
        let route = (|| -> Result<_> {
            if input.bypass && !was_bypass && input.online && Lease::load()?.suspended {
                monitor.last_check = None;
                monitor.poll(input, desktop, current)?;
            }
            gateway.poll(input, desktop, &hub, &current)
        })();
        if input.bypass != was_bypass {
            // Refusals sampled before switching owners do not confirm a
            // failure of the endpoint handed back by the gateway.
            monitor.refused = None;
            monitor.last_check = None;
        }
        was_bypass = input.bypass;
        let ok = route.is_ok();
        let (port, info) =
            route.unwrap_or_else(|_| (0, "独立直连设置未确认，请检查 Windows 代理".to_owned()));
        let result = if input.bypass || !ok {
            Some(String::new())
        } else {
            monitor.poll(input, desktop, current).unwrap_or_else(|_| {
                monitor.last_check = None;
                Some("直连设置未确认，请检查 Windows 代理".into())
            })
        };
        if let Ok(mut e) = engine.lock() {
            if e.direct_input() == input {
                if let Some(status) = result {
                    e.direct_status = status;
                }
                e.bypass_port = port;
                e.bypass_status = info;
            }
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    let _ = bypass::park(desktop);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Input, Lease) {
        (
            Input {
                enabled: true,
                bypass: false,
                online: true,
                applied: true,
                port: 7897,
            },
            Lease {
                port: 7897,
                fields: Fields { lan: 3, vars: 31 },
                suspended: false,
                pending: None,
            },
        )
    }

    #[test]
    fn off_only_after_a_verified_port_stays_closed() {
        let (up, lease) = fixture();
        let down = Input {
            online: false,
            applied: false,
            ..up
        };
        let mut monitor = Monitor::default();
        let at = Instant::now();
        assert_eq!(monitor.step(up, lease, Probe::Verified, at), Step::Live);
        assert_eq!(monitor.step(down, lease, Probe::Refused, at), Step::Wait);
        assert_eq!(
            monitor.step(down, lease, Probe::Unknown, at + GRACE),
            Step::Wait
        );
        assert_eq!(
            monitor.step(down, lease, Probe::Refused, at + GRACE),
            Step::Wait
        );
        assert_eq!(
            monitor.step(down, lease, Probe::Refused, at + 2 * GRACE),
            Step::Release
        );
        for (input, record) in [
            (up, lease),
            (down, Lease::default()),
            (
                Input {
                    enabled: false,
                    ..down
                },
                lease,
            ),
            (Input { port: 9999, ..down }, lease),
            (
                down,
                Lease {
                    suspended: true,
                    pending: Some(Fields::default()),
                    ..lease
                },
            ),
        ] {
            for n in 3..5 {
                assert_eq!(
                    monitor.step(input, record, Probe::Refused, at + n * GRACE),
                    Step::Wait
                );
            }
        }
    }

    #[test]
    fn never_claim_a_new_setting_or_restore_an_external_edit() {
        let (_, mut lease) = fixture();
        lease.fields.vars = 0b01111;
        let held = lease.release(Settings {
            active: Fields {
                lan: 0,
                vars: 0b11101,
            },
            ..Default::default()
        });
        assert_eq!(
            held.fields,
            Fields {
                lan: 0,
                vars: 0b01101
            }
        );
        let edited = Settings {
            suspended: Fields {
                lan: 3,
                vars: 0b11001,
            },
            ..Default::default()
        };
        assert_eq!(
            held.restore(7897, edited),
            Fields {
                lan: 0,
                vars: 0b01001
            }
        );
        assert_eq!(held.restore(4433, edited), Fields::default());
        assert_eq!(lease.restore(7897, edited), Fields::default());
    }

    #[test]
    fn interrupted_legacy_pause_rechecks_the_port_and_only_retries_unchanged_fields() {
        let legacy: Lease =
            serde_json::from_str(r#"{"port":7897,"fields":{"lan":3,"vars":31},"suspended":true}"#)
                .unwrap();
        let lease = legacy.release(Settings {
            active: legacy.fields,
            ..Default::default()
        });
        assert_eq!(lease.remaining(), legacy.fields);
        assert!(!lease.status().starts_with("已暂时停用"));
        let down = Input {
            enabled: true,
            ..Default::default()
        };
        let mut monitor = Monitor::default();
        let now = Instant::now();
        assert_eq!(monitor.step(down, lease, Probe::Refused, now), Step::Wait);
        assert_eq!(
            monitor.step(down, lease, Probe::Unknown, now + GRACE),
            Step::Wait
        );
        assert_eq!(
            monitor.step(down, lease, Probe::Refused, now + GRACE),
            Step::Wait
        );
        assert_eq!(
            monitor.step(down, lease, Probe::Refused, now + GRACE * 2),
            Step::Release
        );
        let partial = lease.release(Settings {
            active: Fields {
                lan: 0,
                vars: 0b11000,
            },
            suspended: Fields {
                lan: 3,
                vars: 0b00011,
            },
            ..Default::default()
        });
        assert_eq!(
            partial.remaining(),
            Fields {
                lan: 0,
                vars: 0b11000
            }
        );
        assert_eq!(
            partial.fields,
            Fields {
                lan: 3,
                vars: 0b11011
            }
        );
        let done = partial.release(Settings {
            suspended: partial.fields,
            ..Default::default()
        });
        assert_eq!(done.remaining(), Fields::default());
        let user_enabled = done.release(Settings {
            active: legacy.fields,
            ..Default::default()
        });
        assert_eq!(user_enabled.fields, Fields::default());
        assert_eq!(user_enabled.remaining(), Fields::default());
        let other_port = lease.release(Settings {
            managed_elsewhere: true,
            ..Default::default()
        });
        assert_eq!(other_port.fields, Fields::default());
    }

    #[test]
    fn bypass_handoff_keeps_already_paused_bits_when_retried() {
        let held = Lease::planned(7897, Fields { lan: 3, vars: 31 });
        let partial = held.release(Settings {
            suspended: Fields { lan: 3, vars: 3 },
            ..Default::default()
        });
        let retry = partial.bridge(7897, Fields { lan: 0, vars: 28 });
        assert_eq!(retry.fields, held.fields);
        assert_eq!(retry.remaining(), Fields { lan: 0, vars: 28 });
        let confirmed = retry.release(Settings {
            suspended: held.fields,
            ..Default::default()
        });
        assert_eq!(confirmed.remaining(), Fields::default());
        assert_eq!(confirmed.fields, held.fields);
        let changed = partial.bridge(7898, Fields { lan: 0, vars: 4 });
        assert_eq!(changed.fields, Fields { lan: 0, vars: 4 });
    }

    #[test]
    fn failed_partial_writes_keep_their_retry_bits_and_survive_a_missing_readback() {
        use std::cell::Cell;
        struct PartialDesktop(Cell<Settings>);
        impl Desktop for PartialDesktop {
            fn settings(&self, _: u16) -> Result<Settings> {
                Ok(self.0.get())
            }
            fn apply(&self, port: u16, fields: Fields, restore: bool) -> Result<()> {
                assert_eq!(port, 7897);
                assert!(!restore);
                let mut state = self.0.get();
                assert_eq!(fields, state.active);
                if fields.lan != 0 {
                    state.suspended.lan = fields.lan;
                    state.active.lan = 0;
                    self.0.set(state);
                    anyhow::bail!("interrupted after LAN write")
                }
                state.suspended.vars = fields.vars;
                state.active.vars = 0;
                self.0.set(state);
                Ok(())
            }
            fn redirect(&self, _: u16, _: u16, _: Fields) -> Result<()> {
                unreachable!()
            }
            fn wants_proxy(&self) -> bool {
                true
            }
        }
        let (_, lease) = fixture();
        let desktop = PartialDesktop(Cell::new(Settings {
            active: lease.fields,
            ..Default::default()
        }));
        let saved = Cell::new(lease);
        let save = |entry: &Lease| {
            saved.set(*entry);
            Ok(())
        };
        let plan = lease.release(desktop.0.get());
        assert!(plan.pause(&desktop, save).is_err());
        let retry = saved.get();
        assert_eq!(retry.remaining(), Fields { lan: 0, vars: 31 });
        assert_eq!(
            retry.restore(7897, desktop.0.get()),
            Fields { lan: 3, vars: 0 }
        );
        let result = retry.pause(&desktop, |record| {
            if record.remaining() == Fields::default() {
                anyhow::bail!("interrupted before commit")
            }
            save(record)
        });
        assert!(result.is_err());
        let recovered = saved.get().release(desktop.0.get());
        assert_eq!(recovered.remaining(), Fields::default());
        assert_eq!(recovered.restore(7897, desktop.0.get()), lease.fields);
    }
}
