const fs = require('fs');

const html = fs.readFileSync('/Users/marvin/Downloads/Товары из Китая — OZON.html', 'utf8');

const keywords = ['类目', '佣金', 'SKU', '品牌', '月销量', '月销售额', '日销量', '广告费占比', '参与促销天数', '商品卡浏览量', '商品卡加购率', '长 宽 高', '上架时间', '发货模式', '营业最低价', '营业最高价', '2412484109', 'Night Light', '沥水篮', '12507', '住宅和花园'];

for (const kw of keywords) {
  const pos = html.indexOf(kw);
  if (pos !== -1) {
    console.log('Found:', kw, 'at pos', pos, '->', html.substring(Math.max(0, pos - 50), pos + 100));
  } else {
    console.log('NOT found:', kw);
  }
}
