//! Edge decisions are compiled once per policy, before the first request.
//! Never grow the user's saved rules from observed traffic or tab contents.
use super::{basename, Action, Policy, Rule};
use std::sync::LazyLock;

#[cfg(target_os = "macos")]
pub(crate) const EXE: &str = "Microsoft Edge";
#[cfg(target_os = "linux")]
pub(crate) const EXE: &str = "msedge";
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub(crate) const EXE: &str = "msedge.exe";

pub(crate) fn is_edge(app: &str) -> bool {
    basename(app).eq_ignore_ascii_case(EXE)
}

// Exact label boundaries, including related login, media and asset domains.
// Unknown public sites use the user's own subscription, never a probe to
// third-party services. Keep this list independent of the display-name map.
const PROXY: &str = "
    openai.com chatgpt.com oaistatic.com oaiusercontent.com openrouter.ai
    anthropic.com claude.ai claude.com
    github.com githubusercontent.com githubassets.com github.io github.dev
    githubapp.com ghcr.io githubcopilot.com githubstatus.com github.blog
    google.com google.com.hk googleapis.com googleusercontent.com gstatic.com
    youtube.com youtu.be ytimg.com googlevideo.com youtube-nocookie.com
    gmail.com
    x.com twitter.com twimg.com reddit.com redd.it redditstatic.com
    instagram.com facebook.com fbcdn.net whatsapp.com
    discord.com discord.gg discordapp.com discordapp.net
    telegram.org t.me wikipedia.org wikimedia.org
";
const DIRECT: &str = "
    cn local lan home.arpa localhost
    baidu.com bdstatic.com bilibili.com bilivideo.com hdslb.com b23.tv
    douyin.com douyinpic.com douyinvod.com douyincdn.com byteimg.com
    bytedance.com zijieapi.com volces.com
    tencent.com qq.com gtimg.com wechat.com
    taobao.com tmall.com jd.com alipay.com alicdn.com
    163.com 126.com weibo.com zhihu.com zhimg.com xiaohongshu.com xhscdn.com
    chaoxing.com gitee.com csdn.net deepseek.com doubao.com
    bing.com edge.microsoft.com
";

// Match only domain-bearing requests. IP-only flows and single-label names
// retain their previous app route. domain() already rejects IP literals.
pub(super) const DNS: &str = "[.][A-Za-z][A-Za-z0-9-]*[.]?$";
pub(super) fn dns_host(host: &str) -> bool {
    host.rsplit_once('.').is_some_and(|(_, label)| {
        label
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
    })
}

fn generated(suffix: &str, action: Action) -> Rule {
    Rule {
        // A control prefix cannot collide with a validated user-supplied ID.
        id: format!("\u{1f}edge:{suffix}"),
        app: EXE.into(),
        domain: suffix.into(),
        action,
        automatic: true,
        target: String::new(),
        backup: String::new(),
        disabled: false,
        exact: false,
        game_ports: false,
        game_mode: None,
        accelerator_bypass: false,
        accelerator: String::new(),
    }
}
static BUILTINS: LazyLock<Vec<Rule>> = LazyLock::new(|| {
    PROXY
        .split_ascii_whitespace()
        .map(|h| generated(h, Action::Proxy))
        .chain(
            DIRECT
                .split_ascii_whitespace()
                .map(|h| generated(h, Action::Direct)),
        )
        .chain(std::iter::once(generated("", Action::Follow)))
        .collect()
});

impl Policy {
    // All rule consumers share this order. Defer only Edge's app-wide
    // direct default in automatic ordering. Manual priorities, other apps,
    // blocks, explicit proxy targets and site exceptions stay in control.
    pub fn routes(&self) -> impl Iterator<Item = &Rule> + Clone {
        let defer =
            |r: &&Rule| r.domain.is_empty() && r.action == Action::Direct && is_edge(&r.app);
        let delay = self.edge_auto && !self.manual;
        let rules = self.rules.iter().filter(|r| !r.disabled);
        let auto = if self.edge_auto {
            BUILTINS.as_slice()
        } else {
            &[]
        };
        let later = if delay { self.rules.as_slice() } else { &[] };
        rules
            .filter(move |r| !delay || !defer(r))
            .chain(auto.iter())
            .chain(later.iter().filter(move |r| !r.disabled && defer(r)))
    }
}
