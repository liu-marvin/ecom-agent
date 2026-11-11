/**
 * 诊断脚本：探测 chrome://extensions 页面的 DOM 结构，找出开发者模式开关和扩展项。
 * 运行后会保留 profile 在 /tmp/diagnose-extensions-profile，便于人工检查。
 */
const { spawn } = require('child_process');
const fs = require('fs');
const http = require('http');
const WebSocket = require('ws');
const path = require('path');

const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const EXT = path.resolve(__dirname, '../maozi-plugin-3.0.9');
const PROFILE = '/tmp/diagnose-extensions-profile';
const PORT = '9347';

function sleep(ms) { return new Promise((r) => setTimeout(r, ms)); }

async function httpGet(url) {
  return new Promise((resolve, reject) => {
    http.get(url, (res) => {
      let data = '';
      res.on('data', (chunk) => (data += chunk));
      res.on('end', () => {
        try { resolve(JSON.parse(data)); } catch (e) { resolve(data); }
      });
    }).on('error', reject);
  });
}

async function send(ws, method, params, sessionId) {
  const id = Math.floor(Math.random() * 1e9);
  return new Promise((resolve, reject) => {
    const handler = (data) => {
      const msg = JSON.parse(data.toString());
      if (msg.id === id) {
        ws.off('message', handler);
        if (msg.error) reject(msg.error);
        else resolve(msg.result);
      }
    };
    ws.on('message', handler);
    const payload = { id, method, params };
    if (sessionId) payload.sessionId = sessionId;
    ws.send(JSON.stringify(payload));
  });
}

async function evaluate(sessionId, ws, expression) {
  return send(ws, 'Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true }, sessionId);
}

async function main() {
  console.log('[诊断] 清理旧的临时 profile...');
  if (fs.existsSync(PROFILE)) {
    fs.rmSync(PROFILE, { recursive: true, force: true });
  }
  fs.mkdirSync(path.join(PROFILE, 'Default'), { recursive: true });

  const prefs = JSON.stringify({ extensions: { ui: { developer_mode: true } } });
  fs.writeFileSync(path.join(PROFILE, 'Default', 'Preferences'), prefs);
  fs.writeFileSync(path.join(PROFILE, 'Local State'), prefs);

  const args = [
    '--no-first-run',
    '--no-default-browser-check',
    '--disable-backgrounding-occluded-windows',
    '--disable-sync',
    `--remote-debugging-port=${PORT}`,
    `--user-data-dir=${PROFILE}`,
    `--load-extension=${EXT}`,
    '--enable-unsafe-extension-debugging',
    '--window-size=1280,800',
  ];

  console.log('[诊断] 启动 Chrome...');
  const proc = spawn(CHROME, args, { detached: true });
  await sleep(5000);

  let ws;
  try {
    const version = await httpGet(`http://127.0.0.1:${PORT}/json/version`);
    console.log('[诊断] Chrome 版本:', version.Browser, 'UA:', version['User-Agent']);

    ws = new WebSocket(version.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => { ws.on('open', resolve); ws.on('error', reject); });

    const target = await send(ws, 'Target.createTarget', { url: 'chrome://extensions' });
    const attached = await send(ws, 'Target.attachToTarget', { targetId: target.targetId, flatten: true });
    const sessionId = attached.sessionId;
    await send(ws, 'Runtime.enable', {}, sessionId);

    // 等待页面充分渲染
    for (let i = 0; i < 5; i++) {
      await sleep(1000);
      const docCheck = await evaluate(sessionId, ws, `({
        readyState: document.readyState,
        hasBody: !!document.body,
        bodyTextLen: document.body ? document.body.innerText.length : 0,
        title: document.title
      })`);
      console.log(`[诊断] 页面状态 #${i+1}:`, JSON.stringify(docCheck.result.value));
      if (docCheck.result.value.bodyTextLen > 0) break;
    }

    // 深度探测开发者模式开关
    const devModeProbe = await evaluate(sessionId, ws, `(() => {
      const results = [];
      try {
        // 1. 直接查找 cr-toggle
        const toggles = Array.from(document.querySelectorAll('cr-toggle'));
        results.push({ strategy: 'all-cr-toggle', count: toggles.length, htmls: toggles.slice(0,3).map(t => t.outerHTML.slice(0,300)) });

        // 2. Shadow DOM 层级
        const manager = document.querySelector('extensions-manager');
        results.push({ strategy: 'extensions-manager', found: !!manager, hasShadow: !!(manager && manager.shadowRoot) });
        if (manager && manager.shadowRoot) {
          const toolbar = manager.shadowRoot.querySelector('extensions-toolbar');
          results.push({ strategy: 'extensions-toolbar', found: !!toolbar, hasShadow: !!(toolbar && toolbar.shadowRoot) });
          if (toolbar && toolbar.shadowRoot) {
            const devMode = toolbar.shadowRoot.querySelector('#devMode');
            const toggle = toolbar.shadowRoot.querySelector('#devMode cr-toggle');
            results.push({
              strategy: 'devMode-toggle',
              devModeFound: !!devMode,
              toggleFound: !!toggle,
              toggleChecked: toggle ? !!toggle.checked : null,
              devModeHTML: devMode ? devMode.outerHTML.slice(0,500) : null,
              toolbarText: toolbar.textContent.slice(0,200)
            });
          }
        }

        // 3. 所有 checkbox/input
        const inputs = Array.from(document.querySelectorAll('input[type="checkbox"]'));
        results.push({ strategy: 'all-checkboxes', count: inputs.length });

        // 4. 文本搜索
        const text = document.body ? document.body.innerText : '';
        results.push({ strategy: 'text-search', hasDevText: /开发者模式|Developer mode|Режим разработчика/i.test(text), textPreview: text.slice(0,500) });

        // 5. 所有扩展项
        const items = Array.from(document.querySelectorAll('extensions-item'));
        results.push({ strategy: 'extensions-items', count: items.length });
      } catch (e) {
        results.push({ error: String(e) });
      }
      return results;
    })()`);
    console.log('[诊断] 开发者模式深度探测:');
    console.log(JSON.stringify(devModeProbe.result.value, null, 2));

    // 检查 /json/list
    const targets = await httpGet(`http://127.0.0.1:${PORT}/json/list`);
    const extTargets = targets.filter(t => t.url && t.url.startsWith('chrome-extension://'));
    console.log('[诊断] chrome-extension targets:', JSON.stringify(extTargets, null, 2));

    // 检查 Preferences 是否被覆盖
    const prefsPath = path.join(PROFILE, 'Default', 'Preferences');
    if (fs.existsSync(prefsPath)) {
      const content = fs.readFileSync(prefsPath, 'utf8');
      const parsed = JSON.parse(content);
      console.log('[诊断] Preferences 中 extensions.ui.developer_mode:', JSON.stringify(parsed.extensions?.ui?.developer_mode));
    }

    console.log('\n[诊断] profile 保留在:', PROFILE);
    console.log('[诊断] 可手动运行: /Applications/Google\\\\ Chrome.app/Contents/MacOS/Google\\\\ Chrome --user-data-dir=' + PROFILE);
  } catch (e) {
    console.error('[诊断] 出错:', e.message || e);
  } finally {
    if (ws && ws.readyState === WebSocket.OPEN) ws.close();
    // 不清理 profile，便于人工检查
  }
}

main();
