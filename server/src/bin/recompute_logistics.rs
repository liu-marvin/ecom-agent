//! 维护工具：按当前物流配置重算某任务下商品的「国际运费 / 建议售价 / 竞品利润」。
//!
//! 使用场景：任务的「运输方式」从固定档位（如 `all_methods`）改成 `auto`（自动匹配最便宜
//! 合规档位）之后，已入库商品行里存的运费仍是旧档位口径，需要一次性重算。
//!
//! 刻意复用生产侧同一套函数（`logistics::calculate_with_value` /
//! `profit::compute_pricing` / `profit::profit_at_price`），不另写一份公式，避免口径漂移。
//!
//! 注意：OGL（Ozon Global Logistics）官方费率已为门到门全含，包含俄罗斯境内尾程派送费用，
//! 不再单独计算/叠加 tail_logistics。
//!
//! 用法（在 `server/` 目录下）：
//! ```text
//! DATA_DIR=$PWD/data cargo run --release --bin recompute_logistics -- --task 148 --method auto
//! ```
//! 默认 dry-run 只打印不写库；确认无误后加 `--apply` 落库。
//! `--rate 0.0821` 可显式指定汇率（默认拉取实时汇率，失败则报错退出）。

use ai_tool_core::{config, db, exchange, logistics, profit};
use rusqlite::params;

struct Args {
    task_id: i64,
    method: Option<String>,
    apply: bool,
    rate: Option<f64>,
}

fn parse_args() -> Result<Args, String> {
    let mut task_id: Option<i64> = None;
    let mut method: Option<String> = None;
    let mut apply = false;
    let mut rate: Option<f64> = None;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--task" => {
                let v = it.next().ok_or("--task 缺少取值")?;
                task_id = Some(v.parse().map_err(|_| format!("--task 不是整数: {v}"))?);
            }
            "--method" => method = Some(it.next().ok_or("--method 缺少取值")?),
            "--rate" => {
                let v = it.next().ok_or("--rate 缺少取值")?;
                rate = Some(v.parse().map_err(|_| format!("--rate 不是数字: {v}"))?);
            }
            "--apply" => apply = true,
            other => return Err(format!("未知参数: {other}")),
        }
    }
    Ok(Args {
        task_id: task_id.ok_or("必须指定 --task <任务ID>")?,
        method,
        apply,
        rate,
    })
}

fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("warn")).init();
    let args = match parse_args() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("参数错误: {e}");
            std::process::exit(2);
        }
    };

    let rt = tokio::runtime::Runtime::new().expect("构建 tokio runtime");
    let rate = match args.rate {
        Some(r) => r,
        None => rt.block_on(async {
            let r = exchange::ensure_rate().await;
            if r <= 0.0 {
                eprintln!("汇率获取失败（可加 --rate <RUB→CNY> 手动指定）");
                std::process::exit(3);
            }
            r
        }),
    };
    println!("汇率: 1 RUB = {rate} CNY");

    // 提现费率走 `app_config` 表，内部也会 `db::db()` 取同一把锁；
    // 必须在持锁前读出来，否则自锁死（曾在本工具上踩过）。
    let withdrawal = config::withdrawal_fee_rate();

    let conn = db::db().lock().expect("db lock");

    let task = conn.query_row(
        "select shipping_method, logistics_provider, domestic_logistics, agent_fee, other_fee, \
         min_profit_margin, price_basis, vat_rate from tasks where id=?1",
        params![args.task_id],
        |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, f64>(2)?,
                r.get::<_, f64>(3)?,
                r.get::<_, f64>(4)?,
                r.get::<_, f64>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, Option<f64>>(7)?.unwrap_or(0.0),
            ))
        },
    );
    let (cur_method, provider, domestic, agent, other, target_margin, price_basis, task_vat_rate) =
        match task {
            Ok(t) => t,
            Err(e) => {
                eprintln!("读取任务 {} 失败: {e}", args.task_id);
                std::process::exit(4);
            }
        };
    let method = args.method.clone().unwrap_or_else(|| cur_method.clone());
    println!(
        "任务 {}: 当前运输方式='{cur_method}'，本次按 '{method}' 计算（物流商 '{provider}'）",
        args.task_id
    );
    println!(
        "任务费率: 国内运费={domestic} 代理费={agent} 其他费={other} 目标利润率={target_margin} 提现费率={}",
        withdrawal
    );

    struct Row {
        id: i64,
        sku: i64,
        weight: f64,
        l: f64,
        w: f64,
        h: f64,
        old_intl: f64,
        _old_tail: f64, // OGL 已含尾程，不再比较 tail_logistics 变化
        source_price: f64,
        source_freight: f64,
        ccr: f64,
        adr: f64,
        follow_lowest: f64,
        collection_price: f64,
        old_my: f64,
        old_cpf: f64,
    }

    let mut rows: Vec<Row> = Vec::new();
    {
        let mut stmt = conn
            .prepare(
                "select id, sku, coalesce(weight_kg,0), coalesce(length_cm,0), coalesce(width_cm,0), \
                 coalesce(height_cm,0), coalesce(intl_logistics,0), coalesce(tail_logistics,0), \
                 coalesce(source_price,0), coalesce(source_freight_price,0), \
                 coalesce(category_commission_rate,0), coalesce(ad_fee_rate,0), \
                 coalesce(follow_lowest_price,0), coalesce(collection_price,0), \
                 coalesce(my_price,0), coalesce(competitor_profit,0) \
                 from collected_products where task_id=?1 order by id",
            )
            .expect("prepare 商品查询");
        let it = stmt
            .query_map(params![args.task_id], |r| {
                let follow_lowest: f64 = r.get(12)?;
                let cp: f64 = r.get(13)?;
                Ok(Row {
                    id: r.get(0)?,
                    sku: r.get(1)?,
                    weight: r.get(2)?,
                    l: r.get(3)?,
                    w: r.get(4)?,
                    h: r.get(5)?,
                    old_intl: r.get(6)?,
                    _old_tail: r.get(7)?,
                    source_price: r.get(8)?,
                    source_freight: r.get(9)?,
                    ccr: r.get(10)?,
                    adr: r.get(11)?,
                    follow_lowest,
                    collection_price: cp,
                    old_my: r.get(14)?,
                    old_cpf: r.get(15)?,
                })
            })
            .expect("执行商品查询");
        for x in it {
            rows.push(x.expect("读取商品行"));
        }
    }

    if rows.is_empty() {
        println!("任务 {} 下没有商品行，无需处理", args.task_id);
        return;
    }

    println!(
        "\n{:>5} {:>12} {:>8} {:>9} {:>9} {:>9} {:>10} {:>10}",
        "id", "sku", "计费重", "运费旧", "运费新", "我的价新", "竞利旧", "竞利新"
    );
    let mut changed = 0usize;
    for r in &rows {
        let intl = logistics::calculate_with_value(
            provider.as_str(),
            method.as_str(),
            r.weight,
            r.l,
            r.w,
            r.h,
            r.collection_price,
        );
        let intl = if intl.get("ok").and_then(|v| v.as_bool()) == Some(true) {
            intl.get("freight")
                .and_then(|v| v.as_f64())
                .unwrap_or(r.old_intl)
        } else {
            println!(
                "  !! id={} 国际运费计算失败（{}），沿用旧值 {}",
                r.id,
                intl.get("error").and_then(|v| v.as_str()).unwrap_or("未知"),
                r.old_intl
            );
            r.old_intl
        };
        // OGL 官方费率已为门到门全含（含俄罗斯境内尾程），不再单独计算 tail_logistics
        let _tail = 0.0;

        // 计算 OGL 电子服务费（基于基准售价卢布）
        let basis_rub = if price_basis == "follow_lowest" {
            r.follow_lowest
        } else {
            r.collection_price
        };
        let ogl_electronic_fee_rub = if rate > 0.0 && basis_rub > 0.0 {
            profit::calc_ogl_electronic_service_fee_rub(basis_rub) * rate
        } else {
            0.0
        };

        // 成本口径与 `pricing_recompute.rs::compute_recompute_pricing` 保持一致：
        // 国内段优先用货源自身运费（含 0=包邮 → 回退任务默认国内运费）。
        // OGL 官方费率已为门到门全含（含俄罗斯境内尾程），不再叠加 tail_logistics。
        let domestic_row = if r.source_freight > 0.0 {
            r.source_freight
        } else {
            domestic
        };
        let input = profit::PricingInput {
            source_price: r.source_price,
            domestic_logistics: domestic_row,
            intl_logistics: intl, // OGL 已含尾程，不再 + tail
            agent_fee: agent,
            other_fee: other,
            return_reserve_rate: 0.0,
            fx_buffer_rate: 0.0,
            packaging_fee: 0.0,
            ogl_electronic_service_fee_rub: ogl_electronic_fee_rub,
            category_commission_rate: r.ccr,
            ad_fee_rate: r.adr,
            withdrawal_fee_rate: withdrawal,
            payment_processing_fee_rate: config::payment_processing_fee_rate(),
            vat_rate: if task_vat_rate.is_finite() && task_vat_rate > 0.0 && task_vat_rate <= 1.0 {
                task_vat_rate
            } else {
                config::vat_rate()
            },
            target_margin,
        };
        // 比价基准由任务的 price_basis 决定（跟卖价 or 采集价），不是「跟卖价优先」。
        let basis_rub = if price_basis == "follow_lowest" {
            r.follow_lowest
        } else {
            r.collection_price
        };
        let basis_rmb = basis_rub * rate;
        let decision = profit::decide_pricing(basis_rmb, &input);
        let my_price = decision.my_price;
        let cpf = if basis_rmb > 0.0 {
            let mut ci = input;
            ci.target_margin = 0.0;
            profit::profit_at_price(basis_rmb, &ci)
                .get("profit")
                .and_then(|v| v.as_f64())
                .unwrap_or(r.old_cpf)
        } else {
            0.0
        };

        let chargeable = {
            let vol = if r.l > 0.0 && r.w > 0.0 && r.h > 0.0 {
                r.l * r.w * r.h / 12000.0
            } else {
                0.0
            };
            r.weight.max(vol)
        };
        println!(
            "{:>5} {:>12} {:>8.3} {:>9.2} {:>9.2} {:>9.2} {:>10.2} {:>10.2}",
            r.id, r.sku, chargeable, r.old_intl, intl, my_price, r.old_cpf, cpf
        );

        // OGL 已含尾程，tail_logistics 写 0；仅比较 intl、my_price、cpf 变化
        let diff = (intl - r.old_intl).abs() > 0.005
            || (my_price - r.old_my).abs() > 0.005
            || (cpf - r.old_cpf).abs() > 0.005;
        if diff {
            changed += 1;
            if args.apply {
                conn.execute(
                    "update collected_products set intl_logistics=?1, tail_logistics=0, \
                     my_price=?2, competitor_profit=?3 where id=?4",
                    params![intl, my_price, cpf, r.id],
                )
                .expect("更新商品行");
            }
        }
    }

    if args.apply {
        if args.method.is_some() && method != cur_method {
            conn.execute(
                "update tasks set shipping_method=?1 where id=?2",
                params![method, args.task_id],
            )
            .expect("更新任务运输方式");
            println!(
                "\n已把任务 {} 的运输方式从 '{cur_method}' 改为 '{method}'",
                args.task_id
            );
        }
        println!("\n已落库：{changed}/{} 行数据有变化", rows.len());
    } else {
        println!(
            "\n[dry-run] {changed}/{} 行将发生变化；确认无误后加 --apply 落库",
            rows.len()
        );
    }
}
