//! Match the exit indicated by a subscription label, not a partial country
//! code in an unrelated word. Ambiguous labels are deliberately left alone.
use std::{collections::HashMap, sync::LazyLock};

// Two-letter codes, common airport codes, full names and flags share a key.
// Hong Kong, Macao and Taiwan are distinct routing regions.
const LABELS: &[(&str, &str, &str)] = &[
    ("HK", "香港", "HKG HONGKONG"),
    ("MO", "澳门 澳門", "MACAO MACAU MFM"),
    ("TW", "台湾 台灣 臺灣 台北 臺北 高雄", "TAIWAN TAIPEI TPE KHH"),
    ("CN", "中国大陆 中國大陸 北京 上海 广州 廣州 深圳", "CHINA BEIJING SHANGHAI"),
    ("JP", "日本 东京 東京 大阪 札幌 福冈 福岡", "JAPAN TOKYO OSAKA NRT HND KIX TYO"),
    ("SG", "新加坡 狮城 獅城", "SINGAPORE SIN"),
    ("KR", "韩国 韓國 首尔 首爾 釜山", "KOREA SEOUL ICN"),
    ("US", "美国 美國 美西 美东 美東 洛杉矶 洛杉磯 西雅图 西雅圖 圣何塞 聖何塞 圣克拉拉 凤凰城 旧金山 舊金山 纽约 紐約 芝加哥 达拉斯", "USA AMERICA LAX SJC SEA SFO DFW NYC JFK ORD PHX SEATTLE DALLAS CHICAGO"),
    ("CA", "加拿大 温哥华 溫哥華 多伦多 多倫多", "CANADA VANCOUVER TORONTO YVR YYZ"),
    ("GB", "英国 英國 伦敦 倫敦", "UK BRITAIN ENGLAND LONDON LHR"),
    ("DE", "德国 德國 法兰克福 法蘭克福 柏林", "GERMANY FRANKFURT FRA BERLIN"),
    ("FR", "法国 法國 巴黎", "FRANCE PARIS CDG"),
    ("NL", "荷兰 荷蘭 阿姆斯特丹", "NETHERLANDS AMSTERDAM AMS"),
    ("AU", "澳大利亚 澳大利亞 澳洲 悉尼 雪梨 墨尔本", "AUSTRALIA SYDNEY MELBOURNE SYD"),
    ("NZ", "新西兰 紐西蘭 奥克兰", "NEWZEALAND AUCKLAND AKL"),
    ("RU", "俄罗斯 俄羅斯 莫斯科", "RUSSIA MOSCOW"),
    ("IN", "印度 孟买 孟買", "INDIA MUMBAI"),
    ("ID", "印度尼西亚 印度尼西亞 印尼 雅加达 雅加達", "INDONESIA JAKARTA"),
    ("MY", "马来西亚 馬來西亞 大马 吉隆坡", "MALAYSIA KUALALUMPUR KUL"),
    ("TH", "泰国 泰國 曼谷", "THAILAND BANGKOK BKK"),
    ("VN", "越南 河内 河內 胡志明", "VIETNAM HANOI"),
    ("PH", "菲律宾 菲律賓 马尼拉 馬尼拉", "PHILIPPINES MANILA"),
    ("TR", "土耳其 伊斯坦布尔", "TURKEY TURKIYE ISTANBUL"),
    ("BR", "巴西 圣保罗 聖保羅", "BRAZIL"),
    ("AR", "阿根廷", "ARGENTINA"),
    ("MX", "墨西哥", "MEXICO"),
    ("ZA", "南非", "SOUTHAFRICA"),
    ("AE", "阿联酋 阿聯酋 迪拜 杜拜", "UAE DUBAI DXB"),
    ("IL", "以色列", "ISRAEL"),
    ("IT", "意大利 義大利 米兰 米蘭", "ITALY MILAN"),
    ("ES", "西班牙 马德里", "SPAIN MADRID"),
    ("PT", "葡萄牙", "PORTUGAL"),
    ("SE", "瑞典 斯德哥尔摩", "SWEDEN STOCKHOLM"),
    ("FI", "芬兰 芬蘭", "FINLAND HELSINKI"),
    ("CH", "瑞士 苏黎世", "SWITZERLAND ZURICH"),
    ("IE", "爱尔兰 愛爾蘭 都柏林", "IRELAND DUBLIN"),
    ("AT", "奥地利 奧地利 维也纳", "AUSTRIA VIENNA"),
    ("PL", "波兰 波蘭", "POLAND WARSAW"),
    ("NO", "挪威", "NORWAY OSLO"),
    ("DK", "丹麦 丹麥", "DENMARK"),
    ("UA", "乌克兰 烏克蘭", "UKRAINE"),
    ("BE", "比利时 比利時", "BELGIUM"),
    ("CZ", "捷克", "CZECHIA PRAGUE"),
    ("HU", "匈牙利", "HUNGARY"),
    ("RO", "罗马尼亚 羅馬尼亞", "ROMANIA"),
    ("LU", "卢森堡 盧森堡", "LUXEMBOURG"),
    ("IS", "冰岛 冰島", "ICELAND"),
    ("CL", "智利", "CHILE"),
    ("EG", "埃及", "EGYPT"),
    ("PK", "巴基斯坦", "PAKISTAN"),
    ("KH", "柬埔寨", "CAMBODIA"),
];

static CODES: LazyLock<HashMap<&'static str, &'static str>> = LazyLock::new(|| {
    let mut table = HashMap::new();
    for &(code, _, aliases) in LABELS {
        table.insert(code, code);
        for alias in aliases.split_whitespace() {
            table.insert(alias, code);
        }
    }
    table
});

fn flag(c: char) -> Option<u8> {
    ('🇦'..='🇿')
        .contains(&c)
        .then(|| (c as u32 - '🇦' as u32) as u8 + b'A')
}

pub(super) fn region(name: &str) -> Option<&'static str> {
    let text = name.to_ascii_uppercase();
    if [
        "剩余",
        "剩餘",
        "套餐",
        "到期",
        "购买",
        "订阅",
        "訂閱",
        "官网",
        "官網",
        "过期",
        "流量重置",
        "重置时间",
        "EXPIRE",
        "TRAFFIC LEFT",
        "REMAINING",
        "HTTP://",
        "HTTPS://",
    ]
    .iter()
    .any(|s| text.contains(s))
    {
        return None;
    }
    let mut found = None;
    let mut note = |r: &'static str| {
        if found.is_some_and(|old| old != r) {
            return None;
        }
        found = Some(r);
        Some(())
    };
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        let Some(a) = flag(c) else { continue };
        let b = flag(chars.next()?)?;
        let key = [a, b];
        note(CODES.get(std::str::from_utf8(&key).ok()?)?)?;
    }
    let text = text
        .replace("印度尼西亚", "印尼")
        .replace("印度尼西亞", "印尼");
    for &(code, aliases, _) in LABELS {
        if aliases.split_whitespace().any(|n| text.contains(n)) {
            note(code)?;
        }
    }
    let mut previous = "";
    for token in text
        .split(|c: char| !c.is_ascii_alphabetic())
        .filter(|s| !s.is_empty())
    {
        let pair = match (previous, token) {
            ("HONG", "KONG") => Some("HK"),
            ("UNITED", "STATES")
            | ("LOS", "ANGELES")
            | ("NEW", "YORK")
            | ("SAN", "JOSE")
            | ("SAN", "FRANCISCO") => Some("US"),
            ("UNITED", "KINGDOM") => Some("GB"),
            ("NEW", "ZEALAND") => Some("NZ"),
            ("KUALA", "LUMPUR") => Some("MY"),
            _ => None,
        };
        if let Some(code) = pair.or_else(|| CODES.get(token).copied()) {
            note(code)?;
        }
        previous = token;
    }
    found
}
