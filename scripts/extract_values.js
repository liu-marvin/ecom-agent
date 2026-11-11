const fs = require('fs');

const html = fs.readFileSync('/Users/marvin/Downloads/Товары из Китая — OZON.html', 'utf8');

// 提取 ERP 面板数据 - 格式: label：</span><span ...>value</span>
function extractValue(label) {
  const pattern = new RegExp(label.replace(/[.*+?^${}()|[\]\\]/g, '\\$&') + '：</span><span[^>]*>([^<]+)</span>');
  const match = html.match(pattern);
  return match ? match[1].trim() : null;
}

// 提取类目
function extractCategory() {
  const pattern = /类目<\/div><div[^>]*><div[^>]*><div[^>]*>([^<]+)</;
  const match = html.match(pattern);
  return match ? match[1].trim() : null;
}

// 提取 rFBS 佣金
function extractRfbsCommission() {
  const pattern = /rFBS佣金：</span><span[^>]*>([^<]+)</;
  const match = html.match(pattern);
  return match ? match[1].trim() : null;
}

// 提取 FBP 佣金
function extractFbpCommission() {
  const pattern = /FBP佣金：</span><span[^>]*>([^<]+)</;
  const match = html.match(pattern);
  return match ? match[1].trim() : null;
}

// 提取价格信息
function extractPrice() {
  // 187 ₽ 638 ₽ -70%
  const pattern = /(\d+)\s*₽\s*(\d+)\s*₽\s*(-?\d+%)?/;
  const match = html.match(pattern);
  return match ? { current: match[1], original: match[2], discount: match[3] } : null;
}

// 提取标题
function extractTitle() {
  const pattern = /Night Light 沥水篮直径28 厘米, 3 升, 6 物品/;
  const match = html.match(pattern);
  return match ? match[0] : null;
}

// 提取评分
function extractRating() {
  const pattern = /(\d+\.\d+)\s*★.*?([\d\s,.]+)\s*评价/;
  const match = html.match(pattern);
  return match ? { rating: match[1], reviews: match[2].trim() } : null;
}

// 提取所有 ERP 数据
const data = {
  product: {
    title: extractTitle(),
    price: extractPrice(),
    rating: extractRating(),
  },
  erp: {
    category: extractCategory(),
    rfbs_commission: extractRfbsCommission(),
    fbp_commission: extractFbpCommission(),
    sku: extractValue('SKU'),
    brand: extractValue('品牌'),
    monthly_sales: extractValue('月销量'),
    monthly_sales_rub: extractValue('月销售额'),
    weekly_turnover: extractValue('周周转动态'),
    daily_sales: extractValue('日销量'),
    daily_sales_rub: extractValue('日销售额'),
    ad_ratio: extractValue('广告费占比'),
    promo_days: extractValue('参与促销天数'),
    promo_discount: extractValue('参与促销的折扣'),
    promo_conversion: extractValue('促销活动的转化率'),
    payment_days: extractValue('付费推广天数'),
    card_views: extractValue('商品卡浏览量'),
    card_add_rate: extractValue('商品卡加购率'),
    search_add_rate: extractValue('搜索目录浏览量'),
    search_conversion: extractValue('搜索目录转化率'),
    display_rate: extractValue('展示转化率'),
    click_rate: extractValue('商品点击率'),
    shipping_mode: extractValue('发货模式'),
    shipping_fee_rate: extractValue('发货取消费'),
    dimensions: extractValue('长 宽 高'),
    weight: extractValue('重'),
    listing_time: extractValue('上架时间'),
    seller_count: extractValue('卖家列表'),
    business_lowest_price: extractValue('营业最低价'),
    business_highest_price: extractValue('营业最高价'),
  }
};

console.log(JSON.stringify(data, null, 2));
