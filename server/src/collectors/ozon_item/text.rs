//! 面板文案的数值解析（中文 / 俄文混排）。
//!
//! 面板字段是「label: value」的人读文案，同一个语义有多种写法：
//! 「₽9.01万」「¥6.50」「+157.2%」「12% 14% 20%」「等11个卖家」「295 x 219 x 115 mm」。
//! 这些解析函数只在 `maozi` 内部使用，故为 `pub(super)`。

use super::units::{kg_capture, parse_grams};

/// 通用首数字提取（支持千分位、小数点、负号）。
pub(super) fn parse_first_num(s: &str) -> f64 {
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit()
            || (chars[i] == '-' && i + 1 < chars.len() && chars[i + 1].is_ascii_digit())
        {
            let mut num = String::new();
            while i < chars.len()
                && (chars[i].is_ascii_digit()
                    || chars[i] == '.'
                    || chars[i] == ','
                    || chars[i] == '-')
            {
                num.push(chars[i]);
                i += 1;
            }
            if let Ok(n) = num.replace(',', "").parse::<f64>() {
                return n;
            }
        }
        i += 1;
    }
    0.0
}

/// 百分比解析：+157.2% / 25.69% / 0.00% → 0.1572 / 0.2569。
pub(super) fn parse_pct(s: &str) -> f64 {
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() || chars[i] == '-' || chars[i] == '+' {
            let start = i;
            let mut num = String::new();
            while i < chars.len()
                && (chars[i].is_ascii_digit()
                    || chars[i] == '.'
                    || chars[i] == ','
                    || chars[i] == '-'
                    || chars[i] == '+')
            {
                num.push(chars[i]);
                i += 1;
            }
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() && chars[i] == '%' {
                if let Ok(n) = num.replace(',', "").parse::<f64>() {
                    return n / 100.0;
                }
            }
            // 不是百分号，跳过这一段继续往后找
            i = start + 1;
        } else {
            i += 1;
        }
    }
    0.0
}

/// 提取所有百分比（佣金：12% 14% 20%）。
pub(super) fn parse_commissions(s: &str) -> Vec<f64> {
    let mut out = Vec::new();
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let start = i;
            let mut num = String::new();
            while i < chars.len()
                && (chars[i].is_ascii_digit() || chars[i] == '.' || chars[i] == ',')
            {
                num.push(chars[i]);
                i += 1;
            }
            while i < chars.len() && chars[i].is_whitespace() {
                i += 1;
            }
            if i < chars.len() && chars[i] == '%' {
                if let Ok(n) = num.replace(',', "").parse::<f64>() {
                    out.push(n / 100.0);
                }
            } else {
                i = start + 1;
            }
        } else {
            i += 1;
        }
    }
    out
}

/// 把「数字 空格 数字」形态的空格（含不换行空格）合并掉，避免 `64 844` 被读成 64。
fn merge_thousand_spaces(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len());
    for (i, &c) in chars.iter().enumerate() {
        let is_sep = matches!(c, ' ' | '\u{a0}' | '\u{2009}' | '\u{202f}');
        if is_sep {
            let prev_digit = out.chars().next_back().is_some_and(|p| p.is_ascii_digit());
            let next_digit = chars.get(i + 1).is_some_and(|n| n.is_ascii_digit());
            if prev_digit && next_digit {
                continue;
            }
        }
        out.push(c);
    }
    out
}

/// 金额解析（含千分位空格与「万」单位）：₽9.01万 → 90100；¥6.50 → 6.5；64 844 → 64844。
fn parse_amount(s: &str) -> f64 {
    let normalized = merge_thousand_spaces(s);
    let n = parse_first_num(&normalized);
    if normalized.contains('万') {
        n * 10000.0
    } else {
        n
    }
}

/// 卢布金额解析：₽9.01万 → 90100；₽500 → 500；0.00₽ → 0。
///
/// 注意：本函数**不校验币种**，把「¥」开头的金额传进来会原样返回人民币数值。
/// 面板金额一律用 [`parse_rub_amount`] 解析。
pub(super) fn parse_rub(s: &str) -> f64 {
    parse_amount(s)
}

/// 人民币金额解析：¥7815.74 → 7815.74；¥9.57万 → 95700；₽... / ¥6.50 → 6.5。
pub(super) fn parse_rmb(s: &str) -> f64 {
    // 优先取 ¥ 符号后的数字，避免被前面的卢布金额干扰
    // ¥ 是 2 字节 UTF-8 字符 (U+00A5)，用 char_indices 安全跳过
    for (i, ch) in s.char_indices() {
        if ch == '¥' {
            let next_i = i + ch.len_utf8();
            return parse_amount(&s[next_i..]);
        }
    }
    if let Some(pos) = s.find("CNY") {
        // "CNY" 是 3 字节 ASCII，pos+3 一定在字符边界上
        let after_cny = &s[pos..];
        if let Some((idx, _)) = after_cny.char_indices().nth(3) {
            return parse_amount(&after_cny[idx..]);
        }
    }
    parse_amount(s)
}

/// 按标注币种把金额归一到**卢布**。
///
/// 毛子 ERP 面板的币种取决于插件设置：同一字段可能给「₽64 844 ≈ ¥5 323.11」，
/// 也可能只给「¥5 323.11」。后者若直接当卢布入库，会得到偏小约 1/汇率（约 12 倍）
/// 的假价格，进而把竞品利润、利润达标判定一起带偏。
///
/// - 含 `₽` / `руб` / `RUB` → 按卢布解析。
/// - 只含 `¥` / `CNY` → 按人民币解析后除以汇率折算成卢布。
/// - 无币种标识 → 沿用旧行为（按卢布解析）。
/// - 汇率未知（`rate <= 0`）时返回 0（视为未采到），不返回猜测值。
pub(super) fn parse_rub_amount(s: &str, rate: f64) -> f64 {
    if s.trim().is_empty() {
        return 0.0;
    }
    let lower = s.to_lowercase();
    if s.contains('₽') || lower.contains("rub") || lower.contains("руб") {
        return parse_rub(s);
    }
    if s.contains('¥') || lower.contains("cny") {
        if rate > 0.0 {
            return parse_rmb(s) / rate;
        }
        return 0.0;
    }
    parse_rub(s)
}

/// 从「跟卖列表」文本中提取卖家数量。
/// 示例："Aixiang-...等11个卖家" → 11；"zhengchu...等1个卖家" → 1。
/// 格式规律：末尾为「等N个卖家」，提取 N 即可。
pub(super) fn parse_seller_count_from_list(s: &str) -> i64 {
    // 查找「等」字后的数字（「等」是 3 字节 UTF-8，用 char_indices 安全跳过）
    for (i, ch) in s.char_indices() {
        if ch == '等' {
            let next_i = i + ch.len_utf8();
            let n = parse_first_num(&s[next_i..]);
            if n > 0.0 {
                return n.round() as i64;
            }
        }
    }
    // 兜底：从整个文本中提取第一个数字
    parse_first_num(s).round() as i64
}

/// 毫米尺寸解析："295 x 219 x 115 mm" / "295×219×115" → (295,219,115)。
pub(super) fn parse_volume_mm(s: &str) -> (f64, f64, f64) {
    let dims: Vec<f64> = s
        .split(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.trim().replace(',', ".").parse::<f64>().ok())
        .take(3)
        .collect();
    (
        dims.first().copied().unwrap_or(0.0),
        dims.get(1).copied().unwrap_or(0.0),
        dims.get(2).copied().unwrap_or(0.0),
    )
}

/// 重量解析为克："195g" → 195；"1.2kg" → 1200；"500克" → 500。
pub(super) fn parse_weight_g(s: &str) -> f64 {
    // 先按克单位解析
    if let Some(g) = parse_grams(s) {
        return g;
    }
    // 再按 kg 解析并转克
    if let Some(kg) = kg_capture(s) {
        return kg * 1000.0;
    }
    0.0
}

#[cfg(test)]
#[path = "tests_text.rs"]
mod tests_text;
