const fs = require('fs');

const html = fs.readFileSync('/Users/marvin/Downloads/Товары из Китая — OZON.html', 'utf8');

// 提取 maozierp-ui shadow root 内容
const idx = html.indexOf('<maozierp-ui');
const shadowIdx = html.indexOf('shadowrootmode="open"', idx);
const contentStart = html.indexOf('>', shadowIdx) + 1;
const templateEnd = html.indexOf('</template>', contentStart);
const shadowContent = html.substring(contentStart, templateEnd);

// 搜索关键数据字段
const keywords = ['类目', '佣金', 'SKU', '品牌', '月销量', '月销售额', '日销量', '广告费占比', '参与促销天数', '商品卡浏览量', '商品卡加购率', '长 宽 高', '重', '上架时间', '发货模式', '营业最低价', '营业最高价'];
for (const kw of keywords) {
  const pos = shadowContent.indexOf(kw);
  if (pos !== -1) {
    console.log('Found:', kw, 'at', pos, '->', shadowContent.substring(pos, pos + 120));
  } else {
    console.log('NOT found:', kw);
  }
}
