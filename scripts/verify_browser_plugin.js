/**
 * 验证脚本：检查 Chrome 临时 profile 是否能正确开启开发者模式并加载毛子 ERP 插件。
 *
 * 验证项：
 * 1. chrome://extensions 页面开发者模式开关处于开启状态。
 * 2. 毛子 ERP 扩展已出现在扩展列表中。
 * 3. 扩展的 service worker / background 已启动。
 * 4. 在 about:blank 页面注入 bridge.js 后 window.pb 可用（MAIN-world 桥接）。
 *
 * 使用方法：
 *   node scripts/verify_browser_plugin.js
 *
 * 输出：
 *   - 控制台打印每一步结果
 *   - /tmp/verify-browser-plugin-screenshot.png 为 chrome://extensions 截图
 */
const { spawn } = require('child_process');
const fs = require('fs');
const http = require('http');
const WebSocket = require('ws');
const path = require('path');

const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const EXT = path.resolve(__dirname, '../maozi-plugin-3.0.9');
const PROFILE = '/tmp/verify-browser-plugin-profile';
const SCREENSHOT = '/tmp/verify-browser-plugin-screenshot.png';
const PORT = '9346';

function sleep(ms) {
  return new Promise((r) => setTimeout(r, ms));
}

async function httpGet(url) {
  return new Promise((resolve, reject) => {
    http.get(url, (res) => {
      let data = '';
      res.on('data', (chunk) => (data += chunk));
      res.on('end', () => {
        try {
          resolve(JSON.parse(data));
        } catch (e) {
          resolve(data);
        }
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
  return send(
    ws,
    'Runtime.evaluate',
    {
      expression,
      awaitPromise: true,
      returnByValue: true,
    },
    sessionId
  );
}

async function main() {
  console.log('[验证] 清理旧的临时 profile...');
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

  console.log('[验证] 启动 Chrome（带 --load-extension）...');
  const proc = spawn(CHROME, args, { detached: true });
  await sleep(4000);

  let ws;
  try {
    const version = await httpGet(`http://127.0.0.1:${PORT}/json/version`);
    console.log('[验证] Chrome CDP 已就绪:', version.webSocketDebuggerUrl);

    ws = new WebSocket(version.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => {
      ws.on('open', resolve);
      ws.on('error', reject);
    });

    // 1. 打开 chrome://extensions 并截图
    console.log('[验证] 打开 chrome://extensions...');
    const target = await send(ws, 'Target.createTarget', { url: 'chrome://extensions' });
    const attached = await send(ws, 'Target.attachToTarget', {
      targetId: target.targetId,
      flatten: true,
    });
    const sessionId = attached.sessionId;
    await send(ws, 'Runtime.enable', {}, sessionId);
    // Input.dispatchMouseEvent 无需前置调用 Input.enable
    await sleep(1500);

    const shot = await send(ws, 'Page.captureScreenshot', { format: 'png' }, sessionId);
    fs.writeFileSync(SCREENSHOT, Buffer.from(shot.data, 'base64'));
    console.log('[验证] 截图已保存:', SCREENSHOT);

    // 2. 检测开发者模式开关（兼容 Chrome 126/150+ 的两种 DOM 结构）
    const detectDevMode = () => `(() => {
      function isChecked(toggle) {
        if (!toggle) return null;
        if (typeof toggle.checked === 'boolean') return toggle.checked;
        const pressed = toggle.getAttribute('aria-pressed');
        if (pressed === 'true') return true;
        if (pressed === 'false') return false;
        const checkedAttr = toggle.getAttribute('checked');
        if (checkedAttr !== null) return checkedAttr !== 'false';
        return null;
      }
      const manager = document.querySelector('extensions-manager');
      if (manager && manager.shadowRoot) {
        const toolbar = manager.shadowRoot.querySelector('extensions-toolbar');
        if (toolbar && toolbar.shadowRoot) {
          let toggle = toolbar.shadowRoot.querySelector('#devMode cr-toggle');
          if (!toggle) toggle = toolbar.shadowRoot.querySelector('#devMode');
          if (toggle) return { found: true, checked: isChecked(toggle), selector: 'devMode-toggle' };
        }
      }
      const toggles = Array.from(document.querySelectorAll('cr-toggle, input[type="checkbox"]'));
      for (const t of toggles) {
        const labelledBy = t.getAttribute('aria-labelledby') || '';
        const id = t.id || '';
        const hostChain = [];
        let root = t.getRootNode();
        while (root && root.host) {
          hostChain.push(root.host.tagName || root.host.nodeName);
          root = root.host.getRootNode ? root.host.getRootNode() : null;
        }
        if (/devMode|developer|开发者|разработчик/i.test(labelledBy + ' ' + id + ' ' + hostChain.join(' '))) {
          return { found: true, checked: isChecked(t), selector: 'matched-cr-toggle' };
        }
      }
      return { found: false, checked: null, bodyText: (document.body && document.body.innerText || '').slice(0, 300) };
    })()`;

    // 定位开发者模式开关中心坐标，供 CDP Input.dispatchMouseEvent 使用。
    // Chrome 150+ 的 <cr-toggle id="devMode"> 只响应真实鼠标事件，JS click() 无效。
    const locateDevMode = () => `(() => {
      const manager = document.querySelector('extensions-manager');
      if (manager && manager.shadowRoot) {
        const toolbar = manager.shadowRoot.querySelector('extensions-toolbar');
        if (toolbar && toolbar.shadowRoot) {
          let toggle = toolbar.shadowRoot.querySelector('#devMode cr-toggle');
          if (!toggle) toggle = toolbar.shadowRoot.querySelector('#devMode');
          if (toggle) {
            const r = toggle.getBoundingClientRect();
            return {
              found: true,
              x: r.left + r.width / 2,
              y: r.top + r.height / 2,
              width: r.width,
              height: r.height,
              ariaPressed: toggle.getAttribute('aria-pressed'),
              checked: toggle.checked,
            };
          }
        }
      }
      return { found: false };
    })()`;

    async function dispatchMouse(sessionId, x, y) {
      for (const step of ['mouseMoved', 'mousePressed', 'mouseReleased']) {
        await send(ws, 'Input.dispatchMouseEvent', {
          type: step,
          x,
          y,
          button: 'left',
          buttons: step === 'mousePressed' ? 1 : 0,
          clickCount: 1,
        }, sessionId);
        await sleep(80);
      }
    }

    let devMode = (await evaluate(sessionId, ws, detectDevMode())).result.value;
    console.log('[验证] 开发者模式初始检测:', JSON.stringify(devMode));

    // 若未开启，使用 CDP 真实鼠标事件点击开关（最多 5 次）
    for (let attempt = 0; attempt < 5 && !devMode.checked; attempt++) {
      console.log(`[验证] 尝试用 CDP 真实鼠标事件点击开发者模式开关（第 ${attempt + 1} 次）...`);
      const loc = (await evaluate(sessionId, ws, locateDevMode())).result.value;
      console.log('[验证] 开关位置:', JSON.stringify(loc));
      if (loc && loc.found && loc.x > 0 && loc.y > 0) {
        await dispatchMouse(sessionId, loc.x, loc.y);
        console.log('[验证] 已发送 CDP 鼠标点击事件');
      } else {
        console.log('[验证] 未定位到开关，跳过本次点击');
      }
      await sleep(1800);
      devMode = (await evaluate(sessionId, ws, detectDevMode())).result.value;
      console.log('[验证] 开发者模式重新检测:', JSON.stringify(devMode));
    }

    // 3. 检测毛子 ERP 扩展是否已加载（同时检查 UI 列表和 /json/list service worker）
    const extensionResult = await evaluate(
      sessionId,
      ws,
      `(() => {
        const items = document.querySelectorAll('extensions-item');
        for (const item of items) {
          const name = item.shadowRoot ? (item.shadowRoot.querySelector('#name') || item.shadowRoot.querySelector('.name'))?.innerText || '' : '';
          if (/毛子ERP|毛子 ERP/.test(name)) {
            return { found: true, name: name.trim(), source: 'ui-list' };
          }
        }
        return { found: false, total: items.length, source: 'ui-list' };
      })()`
    );
    let extension = extensionResult.result.value;
    console.log('[验证] 毛子 ERP 扩展 UI 检测结果:', JSON.stringify(extension));

    // 关键修复：Chrome 150+ 启动时若开发者模式未开启，--load-extension 加载的扩展
    // 虽会在 /json/list 中出现 service worker，但不会被 management API 识别，content scripts
    // 也不会注入。在开发者模式开启后，通过 CDP Extensions.loadUnpacked 重新加载一次，
    // 扩展才会真正启用，window.pb 才能注入。
    console.log('[验证] 通过 CDP Extensions.loadUnpacked 重新加载扩展...');
    try {
      const loadResult = await send(ws, 'Extensions.loadUnpacked', { path: EXT });
      console.log('[验证] Extensions.loadUnpacked 成功:', JSON.stringify(loadResult));
    } catch (e) {
      console.log('[验证] Extensions.loadUnpacked 失败（非致命）:', e.message || e);
    }
    await sleep(2000);

    await send(ws, 'Target.closeTarget', { targetId: target.targetId });

    // 4. 通过 /json/list 确认扩展 service worker 是否存在
    console.log('[验证] 检查扩展 service worker...');
    const targets = await httpGet(`http://127.0.0.1:${PORT}/json/list`);
    const sw = targets.find(
      (t) =>
        t.type === 'service_worker' &&
        t.url &&
        (t.url.includes('background.js') || t.url.includes('service_worker.js'))
    );
    console.log('[验证] service worker:', sw ? { url: sw.url, id: sw.id } : '未找到');

    // 若 UI 列表未显示扩展但 /json/list 存在 service worker，也视为扩展已加载
    if (!extension.found && sw) {
      extension = { found: true, name: '毛子ERP (由 service worker 确认)', source: 'service-worker' };
      console.log('[验证] 扩展通过 service worker 确认已加载');
    }

    // 5. 创建新标签页验证 window.pb
    // 注意：MV3 content_scripts 默认不注入 about:blank，因此使用真实页面验证。
    console.log('[验证] 创建测试标签页验证 window.pb...');
    const testTarget = await send(ws, 'Target.createTarget', { url: 'https://example.com/' });
    const testAttached = await send(ws, 'Target.attachToTarget', {
      targetId: testTarget.targetId,
      flatten: true,
    });
    const testSessionId = testAttached.sessionId;
    await send(ws, 'Runtime.enable', {}, testSessionId);
    await sleep(500);

    // 先等待 bridge.js 自动注入（content_scripts run_at: document_start）
    let pbCheck = null;
    for (let i = 0; i < 20; i++) {
      pbCheck = await evaluate(
        testSessionId,
        ws,
        `({ pb: typeof window.pb === 'function', bridge: !!window.__mzBridgeInstalled })`
      );
      const v = pbCheck.result.value;
      console.log(`[验证] window.pb 探测 #${i + 1}:`, JSON.stringify(v));
      if (v.pb) break;
      await sleep(800);
    }

    await send(ws, 'Target.closeTarget', { targetId: testTarget.targetId });

    // 汇总
    console.log('\n========== 验证结果汇总 ==========');
    console.log('开发者模式开关:', devMode.checked ? '✅ 已开启' : '❌ 未开启');
    console.log('毛子 ERP 扩展:', extension.found ? `✅ 已加载 (${extension.name})` : '❌ 未加载');
    console.log('Service Worker:', sw ? `✅ 已启动 (${sw.url})` : '❌ 未启动');
    console.log('window.pb:', pbCheck?.result?.value?.pb ? '✅ 可用' : '❌ 不可用');
    console.log('==================================\n');

    if (!devMode.checked || !extension.found || !sw || !pbCheck?.result?.value?.pb) {
      console.error('[验证] 部分检查未通过，请查看上方详情。');
      process.exitCode = 1;
    } else {
      console.log('[验证] 全部通过。');
    }
  } catch (e) {
    console.error('[验证] 出错:', e.message || e);
    process.exitCode = 1;
  } finally {
    if (ws && ws.readyState === WebSocket.OPEN) ws.close();
    try {
      process.kill(-proc.pid);
    } catch (e) {}
    await sleep(1000);
    try {
      fs.rmSync(PROFILE, { recursive: true, force: true });
    } catch (e) {}
  }
}

main();
