//! 标题文本信号：归一化、字符二元组、数字锚点、品类族、耗材词。
//!
//! 约束：Ozon 标题语言不固定（俄文/中文都可能），1688/PDD 标题是中文且大量 SEO 堆词。
//! 基础层不比整句字符串，只取语言无关或弱语言相关的信号；跨语言语义比对交给 AI 层。

use std::collections::HashSet;

/// 电商标题噪声词。剥离后再算重合度，避免「包邮/厂家/加厚」把无关商品拉成相似。
const NOISE_WORDS: &[&str] = &[
    "包邮",
    "批发",
    "厂家",
    "直销",
    "新款",
    "热销",
    "高品质",
    "加厚",
    "现货",
    "一件代发",
    "定制",
    "通用",
    "专用",
    "家用",
    "商用",
    "多功能",
    "升级",
    "正品",
    "跨境",
    "爆款",
    "特价",
    "促销",
    "发货",
    "起批",
    "免运费",
    "新品",
    "外贸",
    "源头",
    "工厂",
    "大号",
    "小号",
    "套装",
    "全套",
    "优质",
    "便携式",
    "original",
    "new",
    "hot sale",
    "free shipping",
    "wholesale",
    "high quality",
];

/// 品类族词典：名称 → 能标识该族的关键词（含常见俄文词根）。
///
/// 这是「品类硬门」的唯一数据源。两侧都命中且无交集才判冲突；
/// 任一侧未命中则不做臆断，交给锚点与价格量级。
pub const CATEGORY_FAMILIES: &[(&str, &[&str])] = &[
    (
        "food_waste",
        &[
            "垃圾处理器",
            "食物垃圾",
            "厨余",
            "碎骨机",
            "水槽粉碎",
            "厨余粉碎",
            "измельчител",
        ],
    ),
    (
        "polishing",
        &[
            "研磨",
            "抛光",
            "光亮剂",
            "除油",
            "清洗剂",
            "去毛刺",
            "磨料",
            "研磨液",
            "шлифов",
        ],
    ),
    (
        "lab",
        &[
            "实验室",
            "升降台",
            "水平仪",
            "实验台",
            "铝氧化",
            "培养箱",
            "离心机",
            "лаборатор",
        ],
    ),
    (
        "labeling",
        &["贴标", "不干胶", "标签胶", "瓶贴", "贴标机", "商标胶"],
    ),
    (
        "packaging",
        &[
            "包装袋",
            "手提袋",
            "塑料袋",
            "气泡膜",
            "纸箱",
            "打包带",
            "封箱胶",
        ],
    ),
    (
        "optic",
        &["瞄准", "瞄具", "望远镜", "准星", "光学镜", "照门"],
    ),
    (
        "phone",
        &["手机壳", "钢化膜", "充电宝", "数据线", "手机支架"],
    ),
    (
        "apparel",
        &[
            "连衣裙",
            "卫衣",
            "外套",
            "牛仔裤",
            "t恤",
            "羽绒服",
            "针织衫",
        ],
    ),
    (
        "kitchen_appliance",
        &[
            "炒锅",
            "电饭煲",
            "榨汁机",
            "破壁机",
            "咖啡机",
            "空气炸锅",
            "搅拌碗",
        ],
    ),
    ("auto_part", &["刹车片", "雨刮", "车载", "轮胎", "汽车配件"]),
    ("beauty", &["面膜", "口红", "粉底液", "洗发水", "化妆品"]),
    ("toy", &["积木", "毛绒玩具", "遥控车", "拼图", "娃娃"]),
    (
        "furniture",
        &["花盆", "摆件", "收纳盒", "置物架", "椅子", "书桌"],
    ),
];

/// 耗材 / 配件 / 周边词。命中这些词且 Ozon 侧不属同族，判为耗材配件。
/// 图搜最常见的事故就是拿主图上的文字做联想，召回一堆耗材。
pub const CONSUMABLE_WORDS: &[&str] = &[
    "研磨液",
    "光亮剂",
    "清洗剂",
    "除油剂",
    "去毛刺",
    "磨料",
    "抛光膏",
    "润滑剂",
    "升降台",
    "水平仪",
    "支架",
    "实验台",
    "贴标胶",
    "标签胶",
    "不干胶",
    "瓶贴",
    "包装袋",
    "气泡膜",
    "封箱胶",
    "打包带",
    "保护膜",
    "钢化膜",
    "数据线",
    "收纳袋",
    "说明书",
    "配件",
    "备件",
    "耗材",
    "替换芯",
    "清洁布",
    "垫片",
    "螺丝",
];

/// 归一化：小写 → 只留字母/数字/汉字 → 剥噪声词 → 去空格。
pub fn normalize(text: &str) -> String {
    let lower = text.to_lowercase();
    let mut kept = String::with_capacity(lower.len());
    for ch in lower.chars() {
        if ch.is_alphanumeric() {
            kept.push(ch);
        } else {
            kept.push(' ');
        }
    }
    let mut cleaned = kept.clone();
    for w in NOISE_WORDS {
        cleaned = cleaned.replace(w, " ");
    }
    cleaned.split_whitespace().collect::<Vec<_>>().join("")
}

/// 字符二元组集合。对中文不需要分词，对拉丁词也能保留局部形状。
pub fn bigrams(text: &str) -> HashSet<String> {
    let chars: Vec<char> = normalize(text).chars().collect();
    let mut set = HashSet::new();
    if chars.len() < 2 {
        if let Some(c) = chars.first() {
            set.insert(c.to_string());
        }
        return set;
    }
    for pair in chars.windows(2) {
        set.insert(format!("{}{}", pair[0], pair[1]));
    }
    set
}

/// Dice 系数：2|A∩B| / (|A|+|B|)。任一侧为空返回 0，不送分。
pub fn dice(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    if a.is_empty() || b.is_empty() {
        return 0.0;
    }
    let inter = a.intersection(b).count() as f64;
    (2.0 * inter / (a.len() + b.len()) as f64).min(1.0)
}

fn push_anchor(set: &mut HashSet<String>, raw: &str) {
    let s = raw.trim_matches('.');
    if s.is_empty() {
        return;
    }
    // 只保留有辨识度的数字：两位以上，或单个大数值。单个小数（1/2/3…）不参与。
    let distinctive = s.len() >= 2 || s.parse::<f64>().map(|n| n >= 100.0).unwrap_or(false);
    if distinctive {
        set.insert(s.to_string());
    }
}

/// 抽数字锚点（型号、功率、尺寸、容量）。纯字符扫描，不引正则、不做 unwrap。
pub fn numeric_anchors(text: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    let mut cur = String::new();
    for ch in text.chars() {
        if ch.is_ascii_digit() || (ch == '.' && !cur.is_empty()) {
            cur.push(ch);
        } else {
            push_anchor(&mut set, &cur);
            cur.clear();
        }
    }
    push_anchor(&mut set, &cur);
    set
}

/// Ozon 侧锚点被货源覆盖的比例。Ozon 无锚点时返回 0（未知不等于匹配）。
pub fn anchor_coverage(ozon: &HashSet<String>, source: &HashSet<String>) -> f64 {
    if ozon.is_empty() {
        return 0.0;
    }
    let hit = ozon.intersection(source).count() as f64;
    hit / ozon.len() as f64
}

/// 命中的品类族列表。
pub fn detect_families(text: &str) -> Vec<&'static str> {
    let lower = text.to_lowercase();
    CATEGORY_FAMILIES
        .iter()
        .filter(|(_, kws)| kws.iter().any(|k| lower.contains(k)))
        .map(|(name, _)| *name)
        .collect()
}

/// 两侧都命中品类且无交集 → 品类冲突。
pub fn family_conflict(ozon: &[&str], source: &[&str]) -> bool {
    !ozon.is_empty() && !source.is_empty() && !ozon.iter().any(|f| source.contains(f))
}

/// 命中的耗材词。
pub fn consumable_hits(text: &str) -> Vec<&'static str> {
    let lower = text.to_lowercase();
    CONSUMABLE_WORDS
        .iter()
        .filter(|w| lower.contains(**w))
        .copied()
        .collect()
}

/// 双向倍数。任一侧 <= 0 返回 0（未知），相等返回 1。
pub fn ratio(a: f64, b: f64) -> f64 {
    if a <= 0.0 || b <= 0.0 {
        return 0.0;
    }
    (a / b).max(b / a)
}

/// 中文关键词（供 AI 指纹包含判断兜底）：2~6 字连续汉字片段 + 拉丁型号词。
/// 不依赖分词库，宁可粗一点，也不要因为分词失败把同款判掉。
pub fn fingerprint_keywords(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut han = String::new();
    for ch in text.to_lowercase().chars() {
        if ch.is_alphanumeric() && !('\u{4e00}'..='\u{9fff}').contains(&ch) {
            continue;
        }
        if ('\u{4e00}'..='\u{9fff}').contains(&ch) {
            han.push(ch);
        } else {
            flush_han(&mut han, &mut out);
        }
    }
    flush_han(&mut han, &mut out);
    out.sort();
    out.dedup();
    out
}

fn flush_han(han: &mut String, out: &mut Vec<String>) {
    let chars: Vec<char> = han.chars().collect();
    if chars.len() >= 2 {
        for n in 2..=4.min(chars.len()) {
            for w in chars.windows(n) {
                out.push(w.iter().collect());
            }
        }
    }
    han.clear();
}

/// 判断 `keywords` 中是否有任一词被 `title` 包含。空关键词返回 false（未知不等于命中）。
pub fn any_keyword_contained(keywords: &[String], title: &str) -> bool {
    let lower = title.to_lowercase();
    keywords
        .iter()
        .any(|k| k.chars().count() >= 2 && lower.contains(k))
}
