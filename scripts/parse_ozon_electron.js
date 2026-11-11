/**
 * 使用 Electron BrowserWindow 解析 OZON HTML 文件
 * 等同于 Puppeteer 方案（同为 Chromium 内核）
 * 提取商品基本信息 + 毛子ERP插件面板 Shadow DOM 数据
 */
const { app, BrowserWindow } = require('electron');
const path = require('path');
const fs = require('fs');

const HTML_FILE = '/Users/marvin/Downloads/Товары из Китая — OZON.html';
const OUTPUT_FILE = path.join(__dirname, 'ozon_electron_data.json');

let mainWindow;

async function createWindow() {
  console.log('[Electron] 创建 BrowserWindow...');
  
  mainWindow = new BrowserWindow({
    show: false, // 不显示窗口
    webPreferences: {
      nodeIntegration: false,
      contextIsolation: true
    }
  });

  console.log('[Electron] 加载HTML文件:', HTML_FILE);
  await mainWindow.loadFile(HTML_FILE);
  console.log('[Electron] 页面加载完成');

  // 等待 Shadow DOM 渲染
  await new Promise(resolve => setTimeout(resolve, 3000));

  // 在渲染进程中执行解析
  const data = await mainWindow.webContents.executeJavaScript(`
    (function() {
      const result = {
        extractionTime: new Date().toISOString(),
        sourceFile: window.location.href
      };

      // ========== 1. 商品基本信息 ==========
      const bodyText = document.body.innerText;

      // 价格: 匹配 187 ₽\\n638 ₽\\n−70%（允许换行符）
      const priceMatch = bodyText.match(/(\\d+)\\s*₽\\s*\\n\\s*(\\d+)\\s*₽\\s*\\n\\s*([−\\-]\\d+%)?/);
      result.price = priceMatch ? {
        current: priceMatch[1] + ' ₽',
        original: priceMatch[2] + ' ₽',
        discount: priceMatch[3] || ''
      } : null;

      // 标题: 匹配折扣后的商品名称
      let title = '';
      const titleMatch = bodyText.match(/[−\\-]\\d+%\\s*([^\\n]+?)\\s*\\n\\d+\\.\\d+/);
      if (titleMatch) {
        title = titleMatch[1].trim();
      }
      result.title = title;

      // 评分和评价: 匹配 4.8\\n19,974 评价
      const ratingMatch = bodyText.match(/(\\d+\\.\\d+)\\s*\\n\\s*([\\d\\s,.]+)\\s*评价/);
      result.rating = ratingMatch ? {
        score: ratingMatch[1],
        reviewCount: ratingMatch[2].trim()
      } : null;

      // 商品链接
      const linkEl = document.querySelector('a[href*="/product/"]');
      result.productUrl = linkEl ? linkEl.href : null;

      // 商品图片
      const imgEl = document.querySelector('img[src*="ozone"]');
      result.imageUrl = imgEl ? imgEl.src : null;

      // ========== 2. 毛子ERP插件状态检测 ==========
      const maoziEl = document.querySelector('maozierp-ui');
      result.maoziPlugin = {
        hasElement: !!maoziEl,
        hasShadowRoot: maoziEl ? !!maoziEl.shadowRoot : false,
        status: 'unknown'
      };

      if (maoziEl && maoziEl.shadowRoot) {
        const shadow = maoziEl.shadowRoot;
        const shadowHTML = shadow.innerHTML;
        
        // 检测是否为登录界面
        const isLoginPage = shadowHTML.includes('请登录') || shadowHTML.includes('登录有问题');
        
        if (isLoginPage) {
          result.maoziPlugin.status = 'login_required';
          result.maoziPlugin.message = 'ERP插件需要登录才能显示数据';
        } else {
          result.maoziPlugin.status = 'data_loaded';
        }

        // 尝试提取ERP数据（如果已登录）
        if (!isLoginPage) {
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

          // 提取所有ERP字段
          result.erpData = {
            category: extractByLabel('类目'),
            rfbs_commission: extractByLabel('rFBS佣金'),
            fbp_commission: extractByLabel('FBP佣金'),
            sku: extractByLabel('SKU'),
            brand: extractByLabel('品牌'),
            monthly_sales: extractByLabel('月销量'),
            monthly_sales_rub: extractByLabel('月销售额'),
            weekly_turnover: extractByLabel('周周转动态'),
            daily_sales: extractByLabel('日销量'),
            daily_sales_rub: extractByLabel('日销售额'),
            ad_ratio: extractByLabel('广告费占比'),
            promo_days: extractByLabel('参与促销天数'),
            promo_discount: extractByLabel('参与促销的折扣'),
            promo_conversion: extractByLabel('促销活动的转化率'),
            payment_days: extractByLabel('付费推广天数'),
            card_views: extractByLabel('商品卡浏览量'),
            card_add_rate: extractByLabel('商品卡加购率'),
            search_views: extractByLabel('搜索目录浏览量'),
            search_conversion: extractByLabel('搜索目录转化率'),
            display_rate: extractByLabel('展示转化率'),
            click_rate: extractByLabel('商品点击率'),
            shipping_mode: extractByLabel('发货模式'),
            shipping_fee_rate: extractByLabel('发货取消费'),
            dimensions: extractByLabel('长 宽 高'),
            weight: extractByLabel('重'),
            listing_time: extractByLabel('上架时间'),
            seller_count: extractByLabel('卖家列表'),
            business_lowest_price: extractByLabel('营业最低价'),
            business_highest_price: extractByLabel('营业最高价')
          };
        }
      }

      // ========== 3. 页面其他数据 ==========
      result.pageTextLength = bodyText.length;
      result.pageTextSample = bodyText.substring(0, 500);

      return result;
    })()
  `);

  console.log('[Electron] 数据提取完成');
  console.log('\n========== 提取结果 ==========');
  console.log('商品标题:', data.title || '(未找到)');
  console.log('当前价格:', data.price?.current || '(未找到)');
  console.log('原价:', data.price?.original || '(未找到)');
  console.log('折扣:', data.price?.discount || '(无)');
  console.log('评分:', data.rating?.score || '(未找到)');
  console.log('评价数:', data.rating?.reviewCount || '(未找到)');
  console.log('商品链接:', data.productUrl || '(未找到)');
  console.log('图片链接:', data.imageUrl || '(未找到)');
  console.log('\n毛子ERP插件状态:', data.maoziPlugin.status);
  if (data.maoziPlugin.message) {
    console.log('说明:', data.maoziPlugin.message);
  }

  // 写入JSON文件
  fs.writeFileSync(OUTPUT_FILE, JSON.stringify(data, null, 2), 'utf8');
  console.log('\n[Electron] 数据已写入:', OUTPUT_FILE);

  // 关闭应用
  app.quit();
}

app.whenReady().then(createWindow);

app.on('window-all-closed', () => {
  if (process.platform !== 'darwin') {
    app.quit();
  }
});
