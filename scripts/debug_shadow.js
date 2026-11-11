/**
 * 调试脚本：查看Shadow DOM实际结构
 */
const puppeteer = require('puppeteer-core');
const fs = require('fs');

const HTML_FILE = '/Users/marvin/Downloads/Товары из Китая — OZON.html';

(async () => {
  const browser = await puppeteer.launch({
    executablePath: '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome',
    headless: true,
    args: ['--no-sandbox', '--disable-setuid-sandbox']
  });

  const page = await browser.newPage();
  await page.goto('file://' + HTML_FILE, { waitUntil: 'networkidle0', timeout: 30000 });
  await new Promise(resolve => setTimeout(resolve, 2000));

  // 调试：获取shadow DOM中的span文本内容
  const debug = await page.evaluate(() => {
    const maoziEl = document.querySelector('maozierp-ui');
    if (!maoziEl || !maoziEl.shadowRoot) return { error: 'no shadow root' };

    const shadow = maoziEl.shadowRoot;
    const spans = shadow.querySelectorAll('span');
    const spanTexts = [];
    for (let i = 0; i < spans.length; i++) {
      const text = spans[i].textContent.trim();
      if (text.length > 0 && text.length < 100) {
        spanTexts.push({ index: i, text: text });
      }
    }

    // 也获取div中包含"类目"的元素
    const divs = shadow.querySelectorAll('div');
    const categoryDivs = [];
    for (let i = 0; i < divs.length; i++) {
      if (divs[i].textContent.trim() === '类目') {
        categoryDivs.push({
          index: i,
          className: divs[i].className,
          parentClass: divs[i].parentElement ? divs[i].parentElement.className : '',
          innerHTML: divs[i].parentElement ? divs[i].parentElement.innerHTML.substring(0, 500) : ''
        });
      }
    }

    return { spanCount: spans.length, spanTexts: spanTexts.slice(0, 80), categoryDivs };
  });

  console.log(JSON.stringify(debug, null, 2));

  await browser.close();
})();
