const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { JSDOM } = require('jsdom');

const probe = fs.readFileSync(
  path.join(__dirname, '..', 'maozi_panel_extract.js'),
  'utf8'
);

function extract(panelText) {
  const dom = new JSDOM(
    '<!doctype html><body><div data-mz-widget="1801426198"></div></body>',
    { runScripts: 'outside-only' }
  );
  const el = dom.window.document.querySelector('[data-mz-widget]');
  // jsdom 不实现 innerText，探针用 innerText || textContent，这里显式定义。
  Object.defineProperty(el, 'innerText', { value: panelText, configurable: true });
  return dom.window.eval(probe).data['1801426198'] || {};
}

// 逐档数值精确断言：H1 混串的档数恰好也是 3，只看档数会漏网。
const nums = s =>
  (String(s || '').match(/\d+(?:\.\d+)?\s*%/g) || []).map(x => x.replace('%', '').trim());

const head = '类目：爱好和创作/室内微缩拼装模型\nSKU：1801426198\n';
const cases = [
  ['A 冒号单行', head + 'rFBS佣金：12% 17% 17%\n广告费占比：8.5%\n月销量：120', ['12', '17', '17'], ['8.5']],
  ['B 三Tag黏连无冒号', head + 'rFBS佣金12%17%17%\n广告费占比：8.5%\n月销量：120', ['12', '17', '17'], ['8.5']],
  ['C label与值分行', '类目\n爱好和创作/室内微缩拼装模型\nSKU\n1801426198\nrFBS佣金\n12%\n17%\n17%\n广告费占比\n8.5%\n月销量\n120', ['12', '17', '17'], ['8.5']],
  ['D 空格分隔无冒号', head + 'rFBS佣金 12% 17% 17%\n广告费占比：8.5%\n月销量：120', ['12', '17', '17'], ['8.5']],
  ['E 插件单值(真实形态)', head + 'rFBS佣金：12%\n广告费占比：3.19%\n月销量：120', ['12'], ['3.19']],
  ['F1 值含中文', head + 'rFBS佣金：12%及以上\n广告费占比：3.19%\n月销量：120', ['12'], ['3.19']],
  ['F2 label带后缀', head + 'rFBS佣金（按售价）：12%\n广告费占比（近30天）：8.5%\n月销量：120', ['12'], ['8.5']],
  ['H1 同行混入广告率(既不串档也不丢档)', head + 'rFBS佣金：12% 广告费占比：25.69% 14% 20%\n月销量：120', ['12', '14', '20'], ['25.69']],
  ['H2 三档后接广告率', head + 'rFBS佣金：12% 17% 17% 广告费占比：8.5%\n月销量：120', ['12', '17', '17'], ['8.5']],
  ['I 面板无佣金数据(-)', head + 'rFBS佣金：-\n广告费占比：4.32%\n月销量：120', [], ['4.32']],
  ['J label独占一行+三档挤同一行', '类目\n爱好和创作/室内微缩拼装模型\nSKU\n1801426198\nrFBS佣金\n12% 17% 17%\n广告费占比\n8.5%\n月销量\n120', ['12', '17', '17'], ['8.5']]
];

let failed = 0;
for (const [name, text, wantRates, wantAd] of cases) {
  const f = extract(text);
  const gotRates = nums(f['rFBS佣金']);
  const gotAd = nums(f['广告费占比']);
  let pass = true;
  try {
    assert.deepEqual(gotRates, wantRates);
    assert.deepEqual(gotAd, wantAd);
    // 防止佣金修复顺带把类目/SKU 等其它面板指标静默丢掉（方便排查采集箱其它列为空）。
    assert.ok(String(f['类目'] || '').includes('爱好和创作'), '类目不应丢失');
    assert.equal(String(f['SKU'] || ''), '1801426198', 'SKU 不应丢失');
  } catch (e) {
    pass = false;
    failed++;
  }
  console.log(`${pass ? 'PASS' : 'FAIL'} ${name}: 佣金=${JSON.stringify(gotRates)} 广告=${JSON.stringify(gotAd)} 期望佣金=${JSON.stringify(wantRates)}`);
}
assert.equal(failed, 0, `${failed} 个用例未通过（含数值级精确断言）`);
console.log(`maozi panel commission probe: ${cases.length} cases passed`);
