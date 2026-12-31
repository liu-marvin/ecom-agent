//! 一次商品补搜内复用完整详情，不复用某个颜色的选价或判定。
use crate::source_collector::{probe_href_key, ImageSearchProbe, SourceProduct};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

#[derive(Default, Clone)]
pub(crate) struct Pool(
    Arc<Mutex<BTreeMap<String, SourceProduct>>>,
    Arc<Mutex<BTreeMap<String, ImageSearchProbe>>>,
);

impl Pool {
    pub(super) fn rows(&self) -> Vec<SourceProduct> {
        self.0
            .lock()
            .map(|m| m.values().cloned().collect())
            .unwrap_or_default()
    }
}

#[derive(Clone)]
pub(crate) struct Recall {
    pool: Pool,
    pub(crate) terms: Vec<(String, String)>,
    anchor: String,
    screen: Vec<String>,
    watch: bool,
}

// 父页参数仅辅助召回，不能把某个颜色的属性作为其他 SKU 的同款证明。
pub(super) fn screen_hints(p: &Value) -> Vec<String> {
    let mut hints = Vec::new();
    let field = &p["characteristics_all"];
    let parsed = field
        .as_str()
        .and_then(|s| serde_json::from_str::<Value>(s).ok());
    for row in parsed
        .as_ref()
        .unwrap_or(field)
        .as_array()
        .into_iter()
        .flatten()
    {
        let key = row["name"].as_str().unwrap_or("").to_lowercase();
        let value = row["value"]
            .as_str()
            .unwrap_or("")
            .replace(',', ".")
            .replace(['х', '×', '*'], "x");
        if key.contains("диагональ экрана")
            && value.parse::<f32>().is_ok_and(|n| (0.5..=4.).contains(&n))
        {
            hints.push(value);
        } else if key.contains("разрешение экрана")
            && value.split_once('x').is_some_and(|(w, h)| {
                [w, h]
                    .iter()
                    .all(|n| n.parse::<u16>().is_ok_and(|v| (80..=2000).contains(&v)))
            })
        {
            hints.push(value);
        }
    }
    hints.truncate(2);
    hints
}

impl Recall {
    pub(super) fn new(pool: Pool, p: &Value, t: &Value, anchor: String) -> Self {
        let title = t["title"].as_str().unwrap_or("").to_lowercase();
        let watch = title.contains("часы") || title.contains("watch");
        let screen = if watch { screen_hints(p) } else { vec![] };
        let mut terms = Vec::new();
        if let Some(size) = screen.first() {
            let suffix = if title.contains("10 ремеш") {
                "套装"
            } else {
                "蓝牙通话"
            };
            let hint = screen.join(" ");
            let gender = if title.contains("женск") {
                "女款"
            } else {
                ""
            };
            terms.push((size.clone(), format!("{hint} {gender}智能手表 {suffix}")));
        }
        Self {
            pool,
            terms,
            anchor,
            screen,
            watch,
        }
    }

    // 仅在本商品的本次任务内共享同一关键词结果；不缓存空页、验证页及登录页。
    pub(crate) fn cached_query(&self, query: &str) -> Option<ImageSearchProbe> {
        self.pool.1.lock().ok()?.get(query).cloned()
    }

    pub(crate) fn remember_query(&self, query: &str, probe: &ImageSearchProbe) {
        if !probe.guest && !probe.no_result && !probe.first_few_hrefs.is_empty() {
            if let Ok(mut cache) = self.pool.1.lock() {
                cache.insert(query.to_owned(), probe.clone());
            }
        }
    }

    pub(crate) fn record(&self, href: &str, sp: &SourceProduct) {
        if let Ok(mut rows) = self.pool.0.lock() {
            rows.insert(probe_href_key(href), sp.clone());
        }
    }

    pub(crate) fn rank(&self, probe: &mut ImageSearchProbe) {
        let urls = &mut probe.first_few_hrefs;
        let before = urls.len();
        if let Ok(rows) = self.pool.0.lock() {
            urls.retain(|u| !rows.contains_key(&probe_href_key(u)));
        }
        let fresh = urls.len();
        let titles = &probe.card_title_by_href;
        if self.watch {
            urls.retain(|u| {
                !titles.get(u).is_some_and(|s| {
                    selection_core::watch_match::watch_mismatch(
                        "watch",
                        "",
                        s,
                        "",
                        std::iter::empty(),
                    )
                    .is_some()
                        && !s.contains("套装")
                        && !s.contains("10条表带")
                })
            });
        }
        urls.sort_by_cached_key(|u| {
            let s = titles
                .get(u)
                .map(|s| s.to_lowercase().replace(['×', '*'], "x"))
                .unwrap_or_default();
            let identity = !self.anchor.is_empty() && s.contains(&self.anchor);
            let specs = self
                .screen
                .iter()
                .filter(|k| s.contains(k.as_str()))
                .count();
            let retail = ["一件代发", "1件起", "1个起", "单件"]
                .iter()
                .any(|w| s.contains(w));
            (!identity, std::cmp::Reverse(specs), !retail)
        });
        probe.count = urls.len() as u64;
        probe.no_result = urls.is_empty();
        log::info!(
            "[规格召回] 合并={} 已查详情={} 配件预筛={} 新候选={}",
            before,
            before - fresh,
            fresh - urls.len(),
            urls.len()
        );
    }
}
