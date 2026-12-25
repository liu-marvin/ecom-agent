const fs = require('fs');
const content = fs.readFileSync('content-scripts/content.js', 'utf-8');

function extractContext(pattern, windowSize = 800) {
  const results = [];
  let idx = 0;
  while ((idx = content.indexOf(pattern, idx)) !== -1) {
    const start = Math.max(0, idx - 200);
    const end = Math.min(content.length, idx + windowSize);
    results.push({
      index: idx,
      context: content.substring(start, end)
    });
    idx += pattern.length;
    if (results.length >= 2) break;
  }
  return results;
}

// 1. Data panel field definitions (the big data model)
console.log('=== DATA PANEL FIELD DEFINITIONS ===');
const panelPatterns = [
  'soldSumCny',
  'soldSumRub',
  'avgGmvOnAccDaysCny',
  'category",name:"类目"',
  'show:!0,copy:!1',
  'tips:"商品',
  'field:"category"',
  'field:"brand"',
  'field:"soldSum"',
  'field:"gmv"',
  'field:"turnover"',
  'field:"adsRate"',
  'field:"adsCost"',
  'field:"promotion"',
  'field:"discount"',
  'field:"redemptionRate"',
  'field:"views"',
  'field:"clickRate"',
  'field:"addToCartRate"',
  'field:"searchViews"',
  'field:"searchAddToCartRate"',
  'field:"displayConversion"',
  'field:"productClick"',
  'field:"deliveryMode"',
  'field:"cancelRate"',
  'field:"dimensions"',
  'field:"weight"',
  'field:"listDate"',
  'field:"followSellers"',
  'field:"followMinPrice"',
  'field:"followMaxPrice"',
  'field:"sku"',
  'field:"categoryIds"',
  'field:"createDays"',
  'turnover_rate',
  'ads_rate',
  'adsCost',
  'ads_cost',
  'gmv',
  'sum_gmv',
  'period:"monthly"',
  'stock:"any_stock"',
  'sum_gmv_desc',
  'nullableRedemptionRate',
  'qtyViewPdp',
  'custom_click_rate',
  'views',
  'soldSum',
  'bez brenda',
  'без бренда',
  '无品牌',
  'category1',
  'category3',
  'category1Id',
  'category2Id',
  'category3Id',
  'nullableCreateDate',
  'custom_volume',
  'custom_weight',
  'key==="9454"',
  'key==="9455"',
  'key==="9456"',
  'key==="4497"',
  'rFBS',
  'FBP',
  'FBS',
  '发货模式',
  '佣金',
  'commission',
  'rfbsRate',
  'fbpRate',
  'commissionRate',
  'rfbs',
  'fbp',
  'fbs'
];

panelPatterns.forEach(p => {
  const results = extractContext(p, 400);
  results.forEach(r => {
    console.log(`\n--- "${p}" at index ${r.index} ---`);
    console.log(r.context);
    console.log('---END---');
  });
});
