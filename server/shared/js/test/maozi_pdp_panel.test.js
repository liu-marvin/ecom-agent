import test from "node:test";
import assert from "node:assert/strict";
import fs from "node:fs";
import vm from "node:vm";
import path from "node:path";
import { fileURLToPath } from "node:url";

const dir = path.dirname(fileURLToPath(import.meta.url));
const PROBE = fs.readFileSync(path.join(dir, "..", "maozi_pdp_panel.js"), "utf8");

function runProbe(innerText, pathname = "/product/x-1573049234/") {
  const document = {
    querySelector(sel) {
      if (sel !== ".mz-widget-product") return null;
      return innerText === null ? null : { innerText };
    },
  };
  return vm.runInNewContext(PROBE, {
    document,
    location: { pathname, href: "https://www.ozon.ru" + pathname },
  });
}

const PANEL_TEXT = [
  "利润（毛利）",
  "90.71¥",
  "类目：电子产品/虚拟现实配件",
  "rFBS佣金：",
  "12%",
  "12.5%",
  "12.5%",
  "SKU：1573049234",
  "品牌：XREAL",
  "月销量：173",
  "月销售额：₽36.1万 ≈ ¥2.92万",
  "广告费占比：16.49%",
  "长 宽 高：202 x 139 x 30mm",
  "重 量：76g",
].join("\n");

test("PDP 探针解析 .mz-widget-product 并返回与列表探针同构的面板结构", () => {
  const r = runProbe(PANEL_TEXT);
  assert.equal(r.widgets_found, 1);
  const f = r.data["1573049234"];
  assert.ok(f);
  assert.equal(f["类目"], "电子产品/虚拟现实配件");
  assert.equal(f["月销量"], "173");
  assert.equal(f["品牌"], "XREAL");
  assert.equal(f["长宽高"], "202 x 139 x 30mm");
  assert.equal(f["重量"], "76g");
  assert.equal(f["rFBS佣金"], "12%12.5%12.5%");
  assert.equal(f["广告费占比"], "16.49%");
});

test("面板文本缺 SKU 时从 PDP URL 兜底提取", () => {
  const text = PANEL_TEXT.replace("SKU：1573049234\n", "");
  const r = runProbe(text);
  assert.ok(r.data["1573049234"]);
});

test("未渲染 .mz-widget-product 时返回 widgets_found=0", () => {
  const r = runProbe(null);
  assert.equal(r.widgets_found, 0);
  assert.equal(Object.keys(r.data).length, 0);
  assert.equal(r.diagnostic.reason, "widget_absent");
  assert.equal(r.diagnostic.widget_found, false);
});

test("未就绪诊断区分容器空、字段空与 SKU 缺失", () => {
  const empty = runProbe("   \n  ");
  assert.equal(empty.diagnostic.reason, "widget_empty");
  assert.equal(empty.diagnostic.widget_found, true);

  const noFields = runProbe("一些无关文本");
  assert.equal(noFields.diagnostic.reason, "fields_empty");
  assert.equal(noFields.diagnostic.sku_source, "url");

  const noSku = runProbe("一些无关文本", "/product/no-sku/");
  assert.equal(noSku.diagnostic.reason, "sku_missing");
  assert.equal(noSku.diagnostic.sku, "");

  const ok = runProbe(PANEL_TEXT);
  assert.equal(ok.diagnostic.reason, "ok");
  assert.equal(ok.diagnostic.sku_source, "panel");
  assert.ok(ok.diagnostic.fields > 0);
});

test("面板仅渲染占位符骨架时视为未就绪，等待插件异步填入真实值", () => {
  const placeholder = [
    "类目：--", "rFBS佣金：--", "FBP佣金：--", "SKU：--", "品牌：--",
    "月销量：--", "月销售额：--", "月周转动态：--", "日销量：--", "日销售额：--",
    "广告费占比：--", "参与促销天数：--", "参与促销的折扣：--", "促销活动的转化率：--",
    "付费推广天数：--", "商品卡浏览量：--", "商品卡加购率：--", "搜索目录浏览量：--",
    "搜索目录加购率：--", "展示转化率：--", "商品点击率：--", "发货模式：--",
    "退货取货费：--", "退货取消率：--", "长宽高：--", "重量：--", "上架时间：--",
  ].join("\n");
  const pending = runProbe(placeholder);
  assert.equal(pending.widgets_found, 0, "占位符骨架不应让轮询提前退出");
  assert.equal(pending.diagnostic.reason, "widget_placeholder");
  assert.equal(pending.diagnostic.sku_source, "url");
  assert.equal(pending.diagnostic.sku, "1573049234");
  assert.ok(pending.diagnostic.fields >= 26);

  const filled = runProbe(placeholder.replace("月销量：--", "月销量：173"));
  assert.equal(filled.widgets_found, 1);
  assert.equal(filled.diagnostic.reason, "ok");
});

test("主售价排除银行优惠和划线价", () => {
  const box = {
    innerText: "3 685 ₽\nС банками\n4 094 ₽\n12 999 ₽\nС другими банками",
    querySelectorAll: () => ["3 685 ₽", "4 094 ₽", "12 999 ₽"].map(innerText => ({ innerText, closest: () => null })),
  };
  const result = vm.runInNewContext(PROBE, {
    document: { querySelector: sel => sel === ".mz-widget-product" ? { innerText: "SKU：5249650090\n月销量：217" } : box },
    location: { pathname: "/product/r36t-5249650090/" },
    getComputedStyle: () => ({ textDecorationLine: "none" }),
  });
  assert.equal(result.listingPrice, 4094);
});

test("S518 同款页补重量和报价，不把暂无数据当作月销零", () => {
  const texts = {
    ".mz-widget-product": "SKU：250831398\n月销量：暂无数据\n类目：暂无数据\n跟卖最低价：--",
    '[data-widget="webBestSeller"]': "Есть дешевле\nот 442 ₽\n2",
    '[data-widget="webCharacteristics"]': "Артикул\n250831398\nВес товара, г\n20\n",
  };
  const probe = sku => vm.runInNewContext(PROBE, {
    document: {querySelector: key => texts[key] ? {innerText:texts[key]} : null},
    location: {pathname:"/product/" + sku + "/"},
  });
  const row = probe(250831398);
  assert.equal(row.diagnostic.sales_missing, true);
  assert.equal(row.data[250831398]["重量"], "20g");
  assert.equal(row.data[250831398]["跟卖最低价"], "₽442");
  assert.equal(probe(250831399).widgets_found, 0);
});
