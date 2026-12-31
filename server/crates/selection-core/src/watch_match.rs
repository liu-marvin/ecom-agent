//! 整表找源的硬冲突。只用商品标题、类目与实际货源名称/规格；
//! 描述和其他可选规格可能包含配件清单，不作为单卖配件的证据。

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatchMismatch {
    Accessory,
    ChildConnectivity,
}

fn any(text: &str, words: &[&str]) -> bool {
    words.iter().any(|word| text.contains(word))
}

fn normalize(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace() && !matches!(c, '-' | '‑' | '–'))
        .collect()
}

fn accessory(text: &str) -> bool {
    // “智能手表带蓝牙通话”的“带”是动词，而非表带。
    let text = if text.contains("手表带") {
        [
            "蓝牙", "通话", "定位", "插卡", "电话", "gps", "nfc", "sim", "摄像", "支付", "心率",
        ]
        .iter()
        .fold(text.to_owned(), |s, feature| {
            s.replace(&format!("手表带{feature}"), "手表")
        })
    } else {
        text.to_owned()
    };
    any(&text, ACCESSORIES)
}

const ACCESSORIES: &[&str] = &[
    "表带",
    "腕带",
    "表绳",
    "仅配件",
    "不含手表",
    "不含主机",
    "保护套",
    "表盘膜",
    "表盘壳",
    "屏幕膜",
    "strapfor",
    "bandfor",
    "casefor",
    "straponly",
    "bandonly",
    "watchcharger",
    "表链",
    "表壳",
    "保护壳",
    "表膜",
    "贴膜",
    "钢化膜",
    "保护膜",
    "充电线",
    "充电底座",
    "充电器",
    "替换带",
    "表扣",
    "米兰尼斯带",
    "watchband",
    "watchstrap",
    "replacementstrap",
    "screenprotector",
    "watchcase",
    "ремешок",
    "ремешкидля",
    "браслетдля",
    "чехолдля",
    "стеклодля",
    "зарядкадля",
];

/// 参与计价的规格里，“双表带”通常是整表套餐；明确标注单卖配件时仍否决。
fn accessory_variant(spec: &str, paired: bool) -> bool {
    let text = normalize(spec);
    any(
        &text,
        &[
            "仅表带",
            "只含表带",
            "不含手表",
            "不含主机",
            "仅配件",
            "单卖表带",
            "表带单卖",
            "表带单独",
        ],
    ) || (accessory(&text)
        && !(paired && text.contains("单表带"))
        && !bundle(&text)
        && !any(
            &text,
            &[
                "双表带",
                "表带颜色随机",
                "标配:",
                "标配：",
                "送表带",
                "含表带",
                "送充电线",
            ],
        ))
}

fn whole_watch(text: &str) -> bool {
    any(text, &["手表", "腕表", "часы", "watch"])
}

fn bundle(text: &str) -> bool {
    whole_watch(text)
        && any(
            text,
            &[
                "赠表带",
                "送表带",
                "含表带",
                "自带表带",
                "赠送一条表带",
                "送一条表带",
                "含两根表带",
                "手表配两条表带",
                "手表带双表带",
                "配两条表带",
                "送腕带",
                "配硅胶表带",
                "送替换表带",
                "智能手表双表带",
                "智能手表含两条表带",
                "手表+表带",
                "手表配表带",
                "附表带",
                "含腕带",
                "送保护膜",
                "送钢化膜",
                "withstrap",
                "withband",
            ],
        )
        && !any(
            text,
            &["仅表带", "单表带", "不含手表", "不含主机", "仅配件"],
        )
}

/// 只拦明确的配件与儿童插卡表错配；通过不代表已经核实品牌、型号。
pub fn watch_mismatch<'a>(
    title: &str,
    category: &str,
    name: &str,
    spec: &str,
    mut selected: impl Iterator<Item = &'a str> + Clone,
) -> Option<WatchMismatch> {
    let title = normalize(title);
    let category = normalize(category);
    if !(whole_watch(&title) || whole_watch(&category))
        || accessory(&category)
        || (accessory(&title) && !bundle(&title))
        || any(
            &title,
            &[
                "длячасов",
                "длясмартчасов",
                "ремешокдля",
                "ремешкидля",
                "браслетдля",
            ],
        )
    {
        return None;
    }

    let name = normalize(name);
    let spec = normalize(spec);
    let paired = selected.clone().any(|s| s.contains("双表带"));
    if selected.any(|s| accessory_variant(s, paired))
        || (accessory(&name) && !bundle(&name))
        || (accessory(&spec) && !bundle(&spec))
    {
        return Some(WatchMismatch::Accessory);
    }

    child_conflict(&title, &category, &name, &spec)
}

fn child_conflict(title: &str, category: &str, name: &str, spec: &str) -> Option<WatchMismatch> {
    let target = format!("{title} {category}");
    let source = format!("{name} {spec}");
    // 成人蓝牙通话表不能替代儿童独立通信表。没有明确冲突时不因缺词拒绝。
    let child = ["детск", "儿童", "小学生", "kids", "child", "学生手表"];
    let cellular = ["sim", "симкарт", "4g", "5g", "全网通", "插卡", "蜂窝"];
    if any(&target, &child)
        && any(&target, &cellular)
        && !any(&source, &child)
        && !any(&source, &cellular)
        && any(
            &source,
            &[
                "蓝牙通话",
                "蓝牙电话",
                "蓝牙接打",
                "男士",
                "女款",
                "女士",
                "成人",
            ],
        )
    {
        return Some(WatchMismatch::ChildConnectivity);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::WatchMismatch;

    fn watch_mismatch(
        title: &str,
        category: &str,
        name: &str,
        spec: &str,
    ) -> Option<WatchMismatch> {
        super::watch_mismatch(title, category, name, spec, std::iter::empty())
    }

    #[test]
    fn accessory_is_not_a_watch_even_when_the_model_matches() {
        for spec in [
            "适用iwatchS12半透明海洋硅胶苹果手表S10表带apple watch ultra4",
            "适用于apple watch手表带不锈钢细网金属卡扣米兰尼斯表带",
            "硅胶腕带",
            "适用Apple Watch两条表带装",
            "智能手表钢化膜",
            "手表保护壳",
            "Apple Watch Strap",
            "ремешок для Apple Watch",
            "手表充电底座",
        ] {
            assert_eq!(
                watch_mismatch("Смарт-часы Apple Watch", "", "Apple Watch", spec),
                Some(WatchMismatch::Accessory),
                "{spec}"
            );
        }
    }

    #[test]
    fn accessory_targets_and_complete_sets_are_not_blocked() {
        for (title, spec) in [
            ("Ремешок для смарт-часов", "智能手表表带"),
            ("Apple Watch band", "苹果手表带"),
            ("手机", "手机保护壳"),
            ("Смарт часы, 2 ремешка", "智能手表赠送表带"),
            ("智能手表", "运动手表带蓝牙通话和支付"),
            ("Smart Watch", "手表+表带"),
            ("Детские смарт часы с SIM", "儿童电话手表全网通定位"),
            ("Детские смарт часы с SIM", "成人儿童插卡蓝牙通话手表"),
        ] {
            assert_eq!(watch_mismatch(title, "", spec, ""), None, "{title}");
        }
    }

    #[test]
    fn paired_strap_options_are_not_standalone_accessories() {
        let check = |spec| {
            super::watch_mismatch(
                "Смарт часы",
                "",
                "智能手表",
                "",
                [spec, "黑色双表带"].into_iter(),
            )
        };
        assert_eq!(check("黑色硅胶单表带"), None);
        assert_eq!(check("仅表带不含主机"), Some(WatchMismatch::Accessory));
    }

    #[test]
    fn child_cellular_watch_rejects_generic_bluetooth_watch() {
        assert_eq!(
            watch_mismatch("Детские смарт часы с SIM", "", "成人蓝牙通话手表", ""),
            Some(WatchMismatch::ChildConnectivity)
        );
        assert_eq!(
            watch_mismatch("男女儿童通用手表", "", "蓝牙通话手表", ""),
            None
        );
    }
}
