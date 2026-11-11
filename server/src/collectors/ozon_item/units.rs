//! 尺寸 / 重量文本解析与风控页判定。
//!
//! 同时被 1688 货源采集（`source_collector`）复用，解析中文重量与尺寸文案。
//! 俄语单位「г」「кг」是多字节 UTF-8，一律在 char 层面处理。

/// 从 "12.5 g" / "500 г" 文本提取克数（排除 kg/кг）。
/// 注意：俄语克单位「г」是多字节 UTF-8 字符，不能按单字节判断，需在 char 层面处理。
/// 已设为 `pub` 供货源模块（source_collector）复用，解析 1688 中文重量文案。
pub fn parse_grams(s: &str) -> Option<f64> {
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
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
            let unit: String = chars[i..]
                .iter()
                .collect::<String>()
                .trim_start()
                .to_lowercase();
            // 克：俄语「г」、中文「克」或拉丁「g」（排除「kg」）；俄语「кг」以 к 开头，自然被排除
            if unit.starts_with('г')
                || unit.starts_with('克')
                || (unit.starts_with('g') && !unit.starts_with("kg"))
            {
                if let Ok(n) = num.replace(',', ".").parse::<f64>() {
                    return Some(n);
                }
            }
            while i < chars.len() && !chars[i].is_whitespace() {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    None
}

/// 从 "20x15x10" / "100 × 70 × 70" / "20 x 15 x 10 см" 文本提取前三段尺寸（cm）。
/// 按「非数字字符」切分（兼容 «см/мм/inch» 等单位的后缀与各种分隔符 x/X/×/*/空格）。
/// 已设为 `pub` 供货源模块（source_collector）复用，解析 1688 中文尺寸文案。
pub fn parse_volume(s: &str) -> Vec<f64> {
    s.split(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.trim().replace(',', ".").parse::<f64>().ok())
        .take(3)
        .collect()
}

/// 纯函数：判断给定 HTML/文本是否为 Ozon 登录/验证码风控拦截页（B-13 / P2-2）。
/// 供单元测试覆盖；运行时由 `Collector::is_intercept_page`（基于实时 DOM）做等价判定。
pub fn is_ozon_intercept_page(html: &str) -> bool {
    let h = html.to_lowercase();
    h.contains("войдите")
        || h.contains("captcha")
        || h.contains("robot")
        || h.contains("подтвердите")
        || h.contains("login.ozon")
        || h.contains("доступ ограничен")
        // Ozon 新版风控页：提示「Похоже, нет соединения / 关闭 VPN / Инцидент...」
        || h.contains("похоже, нет соединения")
        || h.contains("включите vpn")
        || h.contains("перезагрузите роутер")
        || h.contains("подключитесь к другой сети")
        || h.contains("инцидент")
}

/// 从 "1.2 kg" / "0.5 кг" / "1.2 千克" / "1.2 公斤" 文本提取千克数（parse_grams 已排除克单位）。
/// 已设为 `pub` 供货源模块（source_collector）解析 1688 中文重量文案（kg / 千克 / 公斤）。
pub fn kg_capture(s: &str) -> Option<f64> {
    let chars: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() || chars[i] == '.' {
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
            let unit: String = chars[i..]
                .iter()
                .collect::<String>()
                .trim_start()
                .to_lowercase();
            if unit.starts_with("kg")
                || unit.starts_with("кг")
                || unit.starts_with("千克")
                || unit.starts_with("公斤")
            {
                if let Ok(n) = num.replace(',', ".").parse::<f64>() {
                    return Some(n);
                }
            }
            while i < chars.len() && !chars[i].is_whitespace() {
                i += 1;
            }
        } else {
            i += 1;
        }
    }
    None
}
