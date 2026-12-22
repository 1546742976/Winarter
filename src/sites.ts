import { parse } from "tldts";
import { normalizeSite } from "./types";

// Offline labels only. A name helps with search, but never decides routing.
// Never request page titles, read browser history or join unrelated domains.
const titles = new Map(
  Object.entries({
    "github.com": "GitHub",
    "githubusercontent.com": "GitHub 资源",
    "gitlab.com": "GitLab",
    "gitee.com": "Gitee 码云",
    "stackoverflow.com": "Stack Overflow",
    "npmjs.com": "npm",
    "npmjs.org": "npm 仓库",
    "pypi.org": "PyPI",
    "rust-lang.org": "Rust",
    "openai.com": "OpenAI",
    "chatgpt.com": "ChatGPT",
    "claude.ai": "Claude",
    "anthropic.com": "Anthropic",
    "deepseek.com": "DeepSeek",
    "doubao.com": "豆包",
    "google.com": "Google 谷歌",
    "google.com.hk": "Google 香港",
    "googleapis.com": "Google API",
    "googleusercontent.com": "Google 资源",
    "gstatic.com": "Google 静态资源",
    "youtube.com": "YouTube",
    "youtu.be": "YouTube 短链接",
    "googlevideo.com": "YouTube 视频",
    "microsoft.com": "Microsoft 微软",
    "microsoftonline.com": "Microsoft 登录",
    "office.com": "Microsoft 365",
    "live.com": "Microsoft Live",
    "bing.com": "必应 Bing",
    "windowsupdate.com": "Windows 更新",
    "apple.com": "Apple 苹果",
    "icloud.com": "iCloud",
    "baidu.com": "百度",
    "bilibili.com": "哔哩哔哩 Bilibili",
    "b23.tv": "哔哩哔哩短链接",
    "zhihu.com": "知乎",
    "douyin.com": "抖音",
    "xiaohongshu.com": "小红书",
    "weibo.com": "微博",
    "qq.com": "腾讯 QQ",
    "wechat.com": "微信 WeChat",
    "weixin.qq.com": "微信",
    "tencent.com": "腾讯",
    "taobao.com": "淘宝",
    "tmall.com": "天猫",
    "alipay.com": "支付宝",
    "aliyun.com": "阿里云",
    "jd.com": "京东",
    "163.com": "网易",
    "csdn.net": "CSDN",
    "chaoxing.com": "学习通",
    "yuque.com": "语雀",
    "wikipedia.org": "维基百科",
    "arxiv.org": "arXiv",
    "notion.so": "Notion",
    "discord.com": "Discord",
    "telegram.org": "Telegram",
    "t.me": "Telegram 短链接",
    "twitter.com": "Twitter",
    "x.com": "X",
    "reddit.com": "Reddit",
    "netflix.com": "Netflix",
    "steampowered.com": "Steam",
    "steamcommunity.com": "Steam 社区",
    "steamstatic.com": "Steam 资源",
    "epicgames.com": "Epic Games",
    "cloudflare.com": "Cloudflare",
    "amazon.com": "Amazon",
  }),
);

export function siteRoot(host: string) {
  const clean = host.trim().toLowerCase().replace(/\.$/, "");
  const result = parse(clean, {
    allowPrivateDomains: true,
    extractHostname: false,
  });
  // Unknown intranet suffixes are not safe boundaries for a site-wide rule.
  return result.domain &&
    (result.isIcann || result.isPrivate || result.publicSuffix === "test")
    ? result.domain
    : clean;
}

export function siteName(host: string, root = siteRoot(host)) {
  return titles.get(host) || titles.get(root) || root;
}

export function siteQuery(input: string) {
  const query = input.trim().toLowerCase();
  if (
    query.includes("/") ||
    query.includes(":") ||
    query.includes("?") ||
    (/[^\x00-\x7f]/.test(query) && query.includes("."))
  ) {
    try {
      return normalizeSite(query);
    } catch {
      /* while typing */
    }
  }
  return query;
}

export function siteMatches(
  host: string,
  query: string,
  root = siteRoot(host),
) {
  return (
    !query ||
    host.includes(query) ||
    siteName(host, root).toLowerCase().includes(query) ||
    !!titles.get(root)?.toLowerCase().includes(query)
  );
}

// A pasted URL keeps its original host. Choosing the parent is always explicit.
export function siteSuggestion(text: string) {
  const input = text.trim().toLowerCase();
  if (!input) return;
  for (const [host, title] of titles) {
    if (
      title.toLowerCase() === input ||
      (input.length > 1 &&
        title.toLowerCase().split(" ").includes(input) &&
        !title.includes("资源"))
    ) {
      return { host, title };
    }
  }
  try {
    const host = normalizeSite(input);
    const root = siteRoot(host);
    if (host !== root) return { host: root, title: siteName(root) };
  } catch {
    /* incomplete URL */
  }
}

export function siteResults(hosts: string[], input: string, limit = 4) {
  const query = siteQuery(input);
  const sites = new Map<string, string>();
  for (const host of hosts) {
    const root = siteRoot(host);
    if (
      siteMatches(host, query, root) &&
      (!sites.has(root) || host === root || host === query)
    )
      sites.set(root, host);
  }
  return Array.from(sites.values()).slice(0, limit);
}
