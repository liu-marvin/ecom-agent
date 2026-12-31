//! 成色、整机和硬件冲突检查。
use super::{condition, has, models};
use regex::Regex;
pub(super) fn hardware(target: &str, offer: &str) -> Result<(), &'static str> {
    if !has(target, &["r36t", "r36s", "r36h"]) {
        return Ok(());
    }
    if has(
        offer,
        &[
            "512m",
            "512 m",
            "512兆",
            "0.5gb",
            "仿制",
            "高仿",
            "克隆",
            "山寨",
            "无卡",
            "不带卡",
            "不含卡",
        ],
    ) {
        return Err("掌机为缩水版、仿品或无卡版");
    }
    if !models(offer).iter().any(|id| id == "rk3326") {
        return Err("未证实 RK3326");
    }
    let ram = Regex::new(r"(?:^|[^0-9.])1\s*g(?:b)?(?:$|[^a-z0-9])").map_err(|_| "内存规则异常")?;
    let ram_context = Regex::new(r"(?:1\s*g(?:b)?\s*(?:运行内存|运行|运存|ram|ddr|内存)|(?:运存|运行内存|ram|ddr[234]?)\s*[:：]?\s*1\s*g(?:b)?(?:[^a-z0-9]|$))")
        .map_err(|_| "内存规则异常")?;
    if !ram.is_match(offer)
        || !ram_context.is_match(offer)
        || has(
            offer,
            &[
                "512м",
                "0.5g",
                "0,5g",
                "海奇",
                "不可刷",
                "不能刷",
                "不支持刷",
                "假1g",
                "虚标",
                "扩容卡",
            ],
        )
    {
        return Err("未证实 1GB 运行内存");
    }
    let branded = target.contains("r36t") && offer.contains("aislpc");
    if branded && (!offer.contains("3.5") || !has(offer, &["寸", "inch", "″"])) {
        return Err("未证实标准版屏幕尺寸");
    }
    if (branded || target.contains("ddr3")) && !offer.contains("ddr3") {
        return Err("内存类型未确认");
    }
    if (branded || has(target, &["wifi", "wi-fi"]))
        && (!has(offer, &["wifi", "wi-fi"]) || has(offer, &["无wifi", "网络接口无", "不支持wifi"]))
    {
        return Err("无线功能未确认");
    }
    Ok(())
}

pub(super) fn check_kind(target: &str, offer: &str) -> Result<(), &'static str> {
    if condition(target) != condition(offer) {
        return Err("成色不一致：二手或翻新");
    }
    if has(
        offer,
        &[
            "仅配件",
            "配件专用",
            "不含主机",
            "不含整机",
            "非整机",
            "空盒",
            "仅主板",
            "定金",
            "订金",
            "补差价",
            "裸板",
            "仅表带",
            "仅外壳",
        ],
    ) {
        return Err("非整机或非全款");
    }
    if (has(
        target,
        &[
            "r36t",
            "r36s",
            "r36h",
            "игровая приставка",
            "игровая консоль",
            "掌机",
        ],
    ) || models(target).iter().any(|m| m == "g7" || m == "g5"))
        && has(
            offer,
            &[
                "保护壳",
                "收纳包",
                "保护膜",
                "贴膜",
                "硅胶套",
                "替换屏",
                "按键配件",
                "充电线单卖",
            ],
        )
    {
        return Err("掌机配件");
    }
    Ok(())
}

pub(super) fn microphone(target: &str, spec: &str) -> Result<(), &'static str> {
    let count = |s: &str| {
        if has(s, &["2шт", "2 шт", "一拖二", "一拖2"]) {
            2
        } else if has(s, &["1шт", "1 шт", "一拖一", "一拖1"]) {
            1
        } else {
            0
        }
    };
    let ports = |s: &str| {
        (
            has(s, &["type-c", "type c", "typec", "usb-c", "tc头"]),
            has(s, &["lightning", "ip转接头"]),
            has(s, &["转接头", "переходник", "адаптер"]),
        )
    };
    if count(target) == 0 || count(target) != count(spec) {
        return Err("麦克风套装数量未确认");
    }
    let (usb, apple, _) = ports(target);
    if (!usb && !apple) || ports(target) != ports(spec) {
        return Err("接收器接口或转接方式未确认");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn microphone_variants() {
        assert_eq!(condition("一拖二手机话筒"), 0);
        assert_eq!(condition("二手机器 一拖二手机话筒"), 1);
        let target = "микрофон k9 2шт lightning type-c";
        assert!(microphone(target, "k9一拖一type-c接口").is_err());
        assert!(microphone(target, "k9一拖二type-c接口+苹果lightning转接头").is_err());
        assert!(microphone(target, "k9一拖二type-c+lightning双接口").is_ok());
    }
}
