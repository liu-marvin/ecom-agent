//! 单件跟卖：只接受唯一、可售、规格可核对的报价。候选顺序和推荐标记不构成证据。
use regex::Regex;
use rust_decimal::Decimal;

pub struct Quote<'a> {
    pub spec: &'a str,
    pub minimum: i64,
    pub stock: Option<i64>,
    pub price: Decimal,
}

pub struct Demand<'a> {
    pub title: &'a str,
    pub brand: &'a str,
}

fn normalize(text: &str) -> String {
    text.to_lowercase()
        .replace('ё', "е")
        .replace("гб", "gb")
        .replace("мач", "mah")
        .replace("мaч", "mah")
        .replace("мм", "mm")
        .replace("см", "cm")
        .replace("毫安时", "mah")
        .replace("毫安", "mah")
}

fn has(text: &str, terms: &[&str]) -> bool {
    terms.iter().any(|t| text.contains(t))
}

fn colors(text: &str) -> Vec<usize> {
    let cleaned = text
        .replace("蓝海", "")
        .replace("蓝牙", "")
        .replace("红外", "")
        .replace("白牌", "")
        .replace("灰尘", "")
        .replace("粉末", "")
        .replace("黑科技", "");
    let text = cleaned.as_str();
    let groups: &[&[&str]] = &[
        &["黑", "black", "черн"],
        &["白", "white", "белы", "белая", "белое"],
        &["蓝", "blue", "сини", "синя", "голуб"],
        &["红", "red", "красн"],
        &["灰", "gray", "grey", "серый", "серая", "серое"],
        &["粉", "pink", "розов"],
        &["紫", "purple", "фиолет"],
        &["绿", "green", "зелен"],
        &["黄", "yellow", "желт"],
        &["金色", "香槟金", "gold", "золот"],
        &["银", "silver", "серебр"],
        &["米色", "米白", "beige", "бежев"],
    ];
    groups
        .iter()
        .enumerate()
        .filter_map(|(i, g)| has(text, g).then_some(i))
        .collect()
}

fn dimensions(text: &str) -> Vec<String> {
    let Ok(re) = Regex::new(
        r"(?i)([0-9]+(?:[.,][0-9]+)?)\s*(mah|mm|cm|ml|tb|gb?|mb|wh|hz|kg|w)(?:$|[^a-z])",
    ) else {
        return vec![];
    };
    re.captures_iter(text)
        .map(|c| {
            format!(
                "{}{}",
                c[1].replace(',', "."),
                if &c[2] == "gb" { "g" } else { &c[2] }
            )
        })
        .collect()
}

fn models(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| {
            s.len() >= 2
                && s.starts_with(|c: char| c.is_ascii_alphabetic())
                && s.contains(|c: char| c.is_ascii_digit())
        })
        .map(str::to_owned)
        .collect()
}

fn condition(text: &str) -> u8 {
    if has(text, &["翻新", "官翻", "翻修", "refurb", "восстановлен"]) {
        2
    } else if has(
        &text.replace("一拖二手机", "一拖二 手机"),
        &["二手", "拆机", "旧机", "б/у", "used "],
    ) {
        1
    } else {
        0
    }
}

#[path = "unit_quote_kind.rs"]
mod kind;

fn exact(target: &str, base: &str, spec: &str) -> Result<(), &'static str> {
    let offer = format!("{base} {spec}");
    kind::check_kind(target, &offer)?;
    let ids = models(&offer);
    let need = models(target);
    let options = models(spec);
    // 领夹麦按选中行核对数量、接口和转接方式，不从同页其他套装借用接口。
    if has(target, &["микрофон", "петлич"]) && need.iter().any(|m| m == "k9" || m == "k8")
    {
        kind::microphone(target, spec)?;
    }
    if has(target, &["sd2vita", "mx4sio"]) {
        let version =
            Regex::new(r"(?:^|[^\d])(\d+\.\d+)(?:[^\d]|$)").map_err(|_| "版本规则异常")?;
        if let Some(v) = version.captures(target) {
            if !offer.contains(&v[1]) {
                return Err("适配器版本未确认");
            }
        }
    }
    if need.is_empty()
        && dimensions(target).is_empty()
        && target.trim() != offer.trim()
        && target.trim() != spec.trim()
    {
        return Err("缺少型号或可核对的规格证据");
    }
    if need.is_empty() && has(target, &["игровая приставка", "игровая консоль", "掌机"])
    {
        return Err("缺少可核对的掌机型号");
    }
    if need
        .iter()
        .any(|m| matches!(m.as_str(), "r36t" | "r36s" | "r36h" | "g7" | "g5"))
        && ids.iter().any(|m| {
            matches!(m.as_str(), "r36t" | "r36s" | "r36h" | "g7" | "g5") && !need.contains(m)
        })
        && !need.iter().any(|m| options.contains(m))
    {
        return Err("混合型号未绑定目标规格");
    }
    if !need.is_empty()
        && options
            .iter()
            .any(|m| !need.contains(m) && !m.starts_with("rk") && !m.starts_with("ddr"))
    {
        return Err("规格行型号冲突");
    }
    if need.iter().any(|m| !ids.contains(m)) {
        return Err("型号不匹配或未标明");
    }
    for suffix in ["max", "pro", "plus", "lite", "mini", "ultra"] {
        if target.contains(suffix) != offer.contains(suffix) {
            return Err("版本不匹配");
        }
    }
    let ten_straps = |s: &str| {
        has(
            s,
            &["10 ремеш", "10条表带", "10根表带", "10表带", "10 straps"],
        )
    };
    if ten_straps(target) != ten_straps(spec) {
        return Err("十条表带套装与普通版不匹配");
    }
    let want = colors(target);
    if want.len() > 1
        || (want.is_empty()
            && need
                .iter()
                .any(|m| matches!(m.as_str(), "g7" | "g5" | "r36t" | "r36s" | "r36h")))
    {
        return Err("目标颜色缺失或冲突");
    }
    if has(target, &["светло-зелен", "light green", "浅绿"])
        && !has(
            if colors(spec).is_empty() {
                &offer
            } else {
                spec
            },
            &["浅绿", "淡绿", "浅绿色", "light green", "светло-зелен"],
        )
    {
        return Err("浅绿色规格未确认");
    }
    let got = colors(spec);
    if !want.is_empty() && want != if got.is_empty() { colors(&offer) } else { got } {
        return Err("颜色不匹配或未标明");
    }
    check_sizes(target, &offer, spec)?;
    if has(target, &["x7m", "x6", "r36s", "r36t", "r36h"]) {
        let count = Regex::new(r"(\d[\d ]*\d)\s*\+?\s*(?:встроенных |ретро )?игр")
            .map_err(|_| "数量规则异常")?;
        if let Some(v) = count.captures(target) {
            let games = v[1].replace(' ', "");
            if ![
                format!("{games}合"),
                format!("{games}款"),
                format!("{games}个游戏"),
                format!("{games}种游戏"),
                format!("{games}游戏"),
            ]
            .iter()
            .any(|t| offer.contains(t))
            {
                return Err("游戏包数量缺失或不符");
            }
        }
    }
    kind::hardware(target, &offer)
}

fn check_sizes(target: &str, offer: &str, spec: &str) -> Result<(), &'static str> {
    if has(target, &["r36t", "r36s", "r36h"])
        && (has(offer, &["无卡", "不带卡", "不带tf", "不含卡", "不含tf"])
            || !dimensions(target)
                .iter()
                .any(|k| k.ends_with('g') && !k.ends_with("kg") && k != "1g"))
    {
        return Err("存储卡规格缺失或冲突");
    }
    let sizes = dimensions(offer);
    let required = dimensions(target);
    // 运行内存 1G 与存储卡独立，不能把并列的多种卡容量当成已选规格。
    let storage = |s: &String| s.ends_with('g') && !s.ends_with("kg") && s != "1g";
    let cards: std::collections::BTreeSet<_> = required.iter().filter(|v| storage(v)).collect();
    if cards.len() > 1 {
        return Err("目标存储容量冲突");
    }
    let row = dimensions(spec);
    if !cards.is_empty() {
        let actual = if row.iter().any(storage) {
            &row
        } else {
            &sizes
        };
        if actual.iter().any(|k| storage(k) && !cards.contains(k)) {
            return Err("存储容量不符或未绑定唯一规格");
        }
    }
    for key in required {
        let unit = key.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
        let same_unit =
            |k: &String| k.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.') == unit;
        let candidates: Vec<_> = row.iter().filter(|k| same_unit(k)).collect();
        if unit == "mah" && sizes.iter().any(|s| same_unit(s) && s != &key) {
            return Err("电池容量声明冲突");
        }
        if !sizes.contains(&key)
            || (!candidates.is_empty() && !candidates.contains(&&key) && key != "1g")
        {
            return Err("容量、尺寸或电池参数不匹配");
        }
    }
    Ok(())
}

// 页面数字常是默认值；明确的批量限制优先于“1 件”。
fn promotional(text: &str) -> bool {
    has(
        text,
        &[
            "新人价",
            "首单价",
            "首购价",
            "券后",
            "折后价",
            "补贴价",
            "限时价",
            "活动价",
            "样品价",
            "拿样价",
            "预售价",
            "拼单价",
            "阶梯价",
            "会员价",
            "老客价",
            "专享价",
            "仅限首单",
            "起拍价",
            "标价非实价",
        ],
    )
}

fn bulk_only(text: &str) -> bool {
    let compact: String = text
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, ':' | '：' | ','))
        .collect();
    let Ok(pattern) = Regex::new(
        r"(?:混批|起批量?|起订量?|起定量?|最少订购|最低购买|至少购买|moq|≥)0*(?:[2-9]|[1-9][0-9]+)(?:[^0-9]|$)|(?:^|[^0-9])0*(?:[2-9]|[1-9][0-9]+)(?:台|件|个|套|只|pcs)?(?:起批|起订|起定|起购|起售|起发|混批|以上起)",
    ) else {
        return true;
    };
    pattern.is_match(&compact)
        || has(
            &compact,
            &["不单卖", "不单售", "不支持单件", "不零售", "不拆卖"],
        )
}

pub fn pick(
    demand: Demand<'_>,
    heading: &str,
    minimum: i64,
    quotes: &[Quote<'_>],
) -> Result<usize, &'static str> {
    if !(0..=1).contains(&minimum) {
        return Err("商品起批量超过一件");
    }
    if quotes.iter().all(|q| q.stock.unwrap_or_default() <= 0) {
        return Err("目标规格缺货或库存未知");
    }
    if heading.trim().is_empty() || demand.title.trim().is_empty() {
        return Err("缺少商品身份信息");
    }
    let base = normalize(heading);
    if promotional(&base) {
        return Err("非长期单件成交价");
    }
    if bulk_only(&base) {
        return Err("商品文字限制批量采购");
    }
    let brand = normalize(demand.brand.trim());
    if !matches!(
        brand.as_str(),
        "" | "无品牌"
            | "без бренда"
            | "нет бренда"
            | "no brand"
            | "暂无数据"
            | "其他"
            | "中性"
    ) && (!base.contains(&brand) || has(&base, &["品牌其他", "品牌中性", "适用于", "兼容品牌"]))
    {
        return Err("品牌不符或缺少品牌证据");
    }
    let target = normalize(demand.title);
    if has(&target, &["r36t", "r36s", "r36h"])
        && matches!(brand.as_str(), "" | "暂无数据")
        && !target.contains("aislpc")
    {
        return Err("掌机目标品牌未知");
    }
    if target.contains("aislpc") && !base.contains("aislpc") {
        return Err("品牌不匹配");
    }
    choose(&target, &base, quotes)
}

fn choose(target: &str, base: &str, quotes: &[Quote<'_>]) -> Result<usize, &'static str> {
    let mut winner = None;
    let mut reason = "缺少可核对的单件报价";
    for (i, q) in quotes.iter().enumerate() {
        if promotional(&normalize(q.spec)) {
            reason = "规格为优惠或非单件实价";
            continue;
        }
        if bulk_only(&normalize(q.spec)) {
            reason = "规格文字限制批量采购";
            continue;
        }
        if q.minimum != 1 {
            reason = "规格起批量非一件或未知";
            continue;
        }
        if q.stock.unwrap_or(0) <= 0 {
            reason = "目标规格缺货或库存未知";
            continue;
        }
        if q.price <= Decimal::ZERO {
            reason = "单件价格无效";
            continue;
        }
        if let Err(why) = exact(target, base, &normalize(q.spec)) {
            reason = why;
            continue;
        }
        if winner.is_some() {
            return Err("多个规格可能匹配，禁止均价或最低价替代");
        }
        winner = Some(i);
    }
    winner.ok_or(reason)
}

/// 子规格必须有可比的行级证据；未知命名不能套用商品级价格。
pub fn verified_variant(demand: &str, quote: &str) -> bool {
    let d = normalize(demand);
    let q = normalize(quote);
    if d.trim().is_empty() || q.trim().is_empty() {
        return false;
    }
    if d.trim() == q.trim() {
        return true;
    }
    let colors_d = colors(&d);
    let dims = dimensions(&d);
    if colors_d.is_empty() && dims.is_empty() {
        return false;
    }
    if !colors_d.is_empty() && colors_d != colors(&q) {
        return false;
    }
    if dims.iter().any(|s| !dimensions(&q).contains(s)) {
        return false;
    }
    let metallic = |s: &str| has(s, &["металлик", "金属", "metallic"]);
    metallic(&d) == metallic(&q)
}
