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

    /// 尾程运费试算。
    ///
    /// 当前仅有 OGL（Ozon Global Logistics）一种物流商，其官方费率已为门到门全含，
    /// 包含俄罗斯境内尾程派送费用。因此该接口仅作兼容保留，返回提示信息。
    pub fn tail_price(
        _weight: f64,
        _length: f64,
        _width: f64,
        _height: f64,
        _region: &str,
    ) -> Value {
        json!({
            "ok": true,
            "configured": false,
            "freight": 0.0,
            "message": "当前物流商为 OGL（Ozon Global Logistics），官方费率已为门到门全含，包含俄罗斯境内尾程派送费用，无需单独计算尾程运费。"
        })
    }
}
