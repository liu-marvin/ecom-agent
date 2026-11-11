/**
 * 使用 Puppeteer + Chrome 浏览器解析 OZON HTML 文件
 * 等同于 Electron BrowserWindow 方案（同为 Chromium 内核）
 * 提取商品基本信息 + 毛子ERP插件面板 Shadow DOM 数据
 */
const puppeteer = require('puppeteer-core');
const path = require('path');
const fs = require('fs');

const HTML_FILE = '/Users/marvin/Downloads/Товары из Китая — OZON.html';
const OUTPUT_FILE = path.join(__dirname, 'ozon_parsed_data.json');

(async () => {
  console.log('[启动] 打开Chrome浏览器...');

  const browser = await puppeteer.launch({
    executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    headless: true,
    args: ['--no-sandbox', '--disable-setuid-sandbox']
  });

  const page = await browser.newPage();
  console.log('[启动] 加载HTML文件:', HTML_FILE);

  await page.goto('file://' + HTML_FILE, { waitUntil: 'networkidle0', timeout: 30000 });
  console.log('[启动] 页面加载完成');

  // 等待 shadow DOM 渲染
  await new Promise(resolve => setTimeout(resolve, 2000));

  // 在浏览器页面内执行解析
  const data = await page.evaluate(() => {
    const result = {};

    // ========== 1. 商品基本信息 ==========
    const bodyText = document.body.innerText;

    // 标题
    const titleEl = document.querySelector('.tsBody500Medium');
    result.title = titleEl ? titleEl.textContent.trim() : '';

    // 价格: 187 ₽ 638 ₽ -70%
    const priceMatch = bodyText.match(/(\d+)\s*₽\s*(\d+)\s*₽\s*(-?\d+%)?/);
    result.price = priceMatch ? {
      current: priceMatch[1] + ' ₽',
      original: priceMatch[2] + ' ₽',
      discount: priceMatch[3] || ''
    } : {};

    // 评分: 4.8 ★ 19 974 评价
    const ratingMatch = bodyText.match(/(\d+\.\d+)\s*★.*?([\d\s,.]+)\s*评价/);
    result.rating = ratingMatch ? {
      score: ratingMatch[1],
      reviewCount: ratingMatch[2].trim()
    } : {};

    // ========== 2. 毛子ERP面板数据（Shadow DOM） ==========
    const maoziEl = document.querySelector('maozierp-ui');
    result.hasMaoziElement = !!maoziEl;
    result.hasShadowRoot = maoziEl ? !!maoziEl.shadowRoot : false;

    if (maoziEl && maoziEl.shadowRoot) {
      const shadow = maoziEl.shadowRoot;

      // 辅助函数: 通过label文本提取对应的value
      function extractByLabel(label) {
        const spans = shadow.querySelectorAll('span');
        for (let i = 0; i < spans.length; i++) {
          const text = spans[i].textContent.trim();
          if (text === label + '：' || text === label + ':') {
            const next = spans[i + 1];
            if (next) return next.textContent.trim();
          }
        }
        return null;
      }

      // 类目
      const allDivs = shadow.querySelectorAll('div');
      let category = null;
      for (let i = 0; i < allDivs.length; i++) {
        if (allDivs[i].textContent.trim() === '类目') {
          const parent = allDivs[i].parentElement;
          if (parent) {
            const nextDiv = parent.querySelector('[class*="c1d_7"]');
            if (nextDiv) category = nextDiv.textContent.trim();
          }
          break;
        }
      }
      result.category = category;

      // 提取所有ERP字段
      result.rfbs_commission = extractByLabel('rFBS佣金');
      result.fbp_commission = extractByLabel('FBP佣金');
      result.sku = extractByLabel('SKU');
      result.brand = extractByLabel('品牌');
      result.monthly_sales = extractByLabel('月销量');
      result.monthly_sales_rub = extractByLabel('月销售额');
      result.weekly_turnover = extractByLabel('周周转动态');
      result.daily_sales = extractByLabel('日销量');
      result.daily_sales_rub = extractByLabel('日销售额');
      result.ad_ratio = extractByLabel('广告费占比');
      result.promo_days = extractByLabel('参与促销天数');
      result.promo_discount = extractByLabel('参与促销的折扣');
      result.promo_conversion = extractByLabel('促销活动的转化率');
      result.payment_days = extractByLabel('付费推广天数');
      result.card_views = extractByLabel('商品卡浏览量');
      result.card_add_rate = extractByLabel('商品卡加购率');
      result.search_views = extractByLabel('搜索目录浏览量');
      result.search_conversion = extractByLabel('搜索目录转化率');
      result.display_rate = extractByLabel('展示转化率');
      result.click_rate = extractByLabel('商品点击率');
      result.shipping_mode = extractByLabel('发货模式');
      result.shipping_fee_rate = extractByLabel('发货取消费');
      result.dimensions = extractByLabel('长 宽 高');
      result.weight = extractByLabel('重');
      result.listing_time = extractByLabel('上架时间');
      result.seller_count = extractByLabel('卖家列表');
      result.business_lowest_price = extractByLabel('营业最低价');
      result.business_highest_price = extractByLabel('营业最高价');
    }

    return result;
  });

  console.log('[解析] 数据提取完成');
  console.log(JSON.stringify(data, null, 2));

  // 写入JSON文件
  fs.writeFileSync(OUTPUT_FILE, JSON.stringify(data, null, 2), 'utf8');
  console.log('\n[完成] 数据已写入:', OUTPUT_FILE);

  await browser.close();
  console.log('[完成] 浏览器已关闭');
})();
