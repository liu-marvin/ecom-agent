//! 物流用例服务：物流商/运费试算配置。
//! 原 `lib.rs` 的 `logistics_providers`/`get_logistics_config`/`save_logistics_config`/
//! `logistics_price`/`logistics_tail_price`。纯委托 `logistics` 模块。
use crate::logistics;
use serde_json::{json, Value};

pub struct LogisticsService;

impl LogisticsService {
    pub fn providers() -> Value {
        logistics::list_providers()
    }

    /// 读取物流商配置（data/logistics.json，用户可编辑的真实合约价）。
    pub fn get_config() -> Value {
        logistics::load_config()
    }

    /// 保存物流商配置（由 UI 编辑后回写）。
    pub fn save_config(cfg: &Value) -> Value {
        let ok = logistics::save_config(cfg);
        json!({ "ok": ok })
    }

    pub fn price(
        provider: &str,
        method: &str,
        weight: f64,
        length: f64,
        width: f64,
        height: f64,
    ) -> Value {
        logistics::calculate(provider, method, weight, length, width, height)
    }

    /// 尾程运费试算：调用 logistics::calculate_tail，按目的地区域计算俄罗斯境内末端配送费。
    pub fn tail_price(weight: f64, length: f64, width: f64, height: f64, region: &str) -> Value {
        logistics::calculate_tail(weight, length, width, height, region)
    }
}
