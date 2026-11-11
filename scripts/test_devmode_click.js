/**
 * 测试脚本：尝试多种方式点击开发者模式开关，看哪种能改变 aria-pressed。
 */
const { spawn } = require('child_process');
const fs = require('fs');
const http = require('http');
const WebSocket = require('ws');
const path = require('path');

const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const EXT = path.resolve(__dirname, '../maozi-plugin-3.0.9');
const PROFILE = '/tmp/test-devmode-click-profile';
const PORT = '9349';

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

async function dispatchMouse(ws, sessionId, type, x, y) {
  return send(ws, 'Input.dispatchMouseEvent', {
    type,
    x,
    y,
    button: 'left',
    buttons: type === 'mousePressed' ? 1 : 0,
    clickCount: 1,
  }, sessionId);
}

async function main() {
  if (fs.existsSync(PROFILE)) fs.rmSync(PROFILE, { recursive: true, force: true });
  fs.mkdirSync(path.join(PROFILE, 'Default'), { recursive: true });
  const prefs = JSON.stringify({ extensions: { ui: { developer_mode: true } } });
  fs.writeFileSync(path.join(PROFILE, 'Default', 'Preferences'), prefs);
  fs.writeFileSync(path.join(PROFILE, 'Local State'), prefs);

  const args = [
    '--no-first-run', '--no-default-browser-check', '--disable-backgrounding-occluded-windows', '--disable-sync',
    `--remote-debugging-port=${PORT}`, `--user-data-dir=${PROFILE}`, `--load-extension=${EXT}`,
    '--enable-unsafe-extension-debugging', '--window-size=1280,800',
  ];

  const proc = spawn(CHROME, args, { detached: true });
  // 轮询等待 CDP 就绪，最多 15 秒
  let version = null;
  for (let i = 0; i < 30; i++) {
    await sleep(500);
    try {
      version = await httpGet(`http://127.0.0.1:${PORT}/json/version`);
      if (version && version.webSocketDebuggerUrl) break;
    } catch (e) {}
  }
  if (!version) {
    console.error('CDP 未能就绪');
    process.exit(1);
  }
  console.log('CDP 已就绪:', version.webSocketDebuggerUrl);

  let ws;
  try {
    ws = new WebSocket(version.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => { ws.on('open', resolve); ws.on('error', reject); });

    const target = await send(ws, 'Target.createTarget', { url: 'chrome://extensions' });
    const attached = await send(ws, 'Target.attachToTarget', { targetId: target.targetId, flatten: true });
    const sessionId = attached.sessionId;
    await send(ws, 'Runtime.enable', {}, sessionId);
    await sleep(2000);

    const getToggle = `(() => {
      const manager = document.querySelector('extensions-manager');
      const toolbar = manager && manager.shadowRoot && manager.shadowRoot.querySelector('extensions-toolbar');
      return toolbar && toolbar.shadowRoot && toolbar.shadowRoot.querySelector('#devMode');
    })()`;

    const getState = `(() => {
      const manager = document.querySelector('extensions-manager');
      const toolbar = manager && manager.shadowRoot && manager.shadowRoot.querySelector('extensions-toolbar');
      const toggle = toolbar && toolbar.shadowRoot && toolbar.shadowRoot.querySelector('#devMode');
      return toggle ? { ariaPressed: toggle.getAttribute('aria-pressed'), checked: toggle.checked } : null;
    })()`;

    console.log('初始状态:', JSON.stringify((await evaluate(sessionId, ws, getState)).result.value));

    // 方法1: 完整 JS 事件序列
    console.log('\n[方法1] 完整 JS 事件序列 (focus + mousedown + mouseup + click + keydown/up)');
    await evaluate(sessionId, ws, `(() => {
      const manager = document.querySelector('extensions-manager');
      const toolbar = manager && manager.shadowRoot && manager.shadowRoot.querySelector('extensions-toolbar');
      const toggle = toolbar && toolbar.shadowRoot && toolbar.shadowRoot.querySelector('#devMode');
      if (!toggle) return { error: 'no toggle' };
      toggle.focus();
      toggle.dispatchEvent(new MouseEvent('mousedown', { bubbles: true, cancelable: true, view: window }));
      toggle.dispatchEvent(new MouseEvent('mouseup', { bubbles: true, cancelable: true, view: window }));
      toggle.dispatchEvent(new MouseEvent('click', { bubbles: true, cancelable: true, view: window }));
      toggle.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true }));
      toggle.dispatchEvent(new KeyboardEvent('keyup', { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true }));
      toggle.dispatchEvent(new KeyboardEvent('keypress', { key: 'Enter', code: 'Enter', bubbles: true, cancelable: true }));
      return { done: true };
    })()`);
    await sleep(1500);
    console.log('方法1后状态:', JSON.stringify((await evaluate(sessionId, ws, getState)).result.value));

    // 方法2: CDP 真实鼠标点击
    console.log('\n[方法2] CDP Input.dispatchMouseEvent 真实鼠标点击');
    const rect = (await evaluate(sessionId, ws, `(() => {
      const manager = document.querySelector('extensions-manager');
      const toolbar = manager && manager.shadowRoot && manager.shadowRoot.querySelector('extensions-toolbar');
      const toggle = toolbar && toolbar.shadowRoot && toolbar.shadowRoot.querySelector('#devMode');
      if (!toggle) return null;
      const r = toggle.getBoundingClientRect();
      return { x: r.left + r.width / 2, y: r.top + r.height / 2, width: r.width, height: r.height };
    })()`)).result.value;
    console.log('开关位置:', JSON.stringify(rect));
    if (rect) {
      await dispatchMouse(ws, sessionId, 'mouseMoved', rect.x, rect.y);
      await sleep(100);
      await dispatchMouse(ws, sessionId, 'mousePressed', rect.x, rect.y);
      await sleep(100);
      await dispatchMouse(ws, sessionId, 'mouseReleased', rect.x, rect.y);
      await sleep(1500);
      console.log('方法2后状态:', JSON.stringify((await evaluate(sessionId, ws, getState)).result.value));
    }

    // 方法3: 直接调用 cr-toggle 的内部方法（如果存在）
    console.log('\n[方法3] 尝试调用 toggle 内部方法');
    await evaluate(sessionId, ws, `(() => {
      const manager = document.querySelector('extensions-manager');
      const toolbar = manager && manager.shadowRoot && manager.shadowRoot.querySelector('extensions-toolbar');
      const toggle = toolbar && toolbar.shadowRoot && toolbar.shadowRoot.querySelector('#devMode');
      if (!toggle) return { error: 'no toggle' };
      // 尝试调用可能存在的公开方法
      const methods = ['click', 'toggle', 'setChecked', 'setValue', 'onClick', 'fire', 'trigger'];
      const results = {};
      for (const m of methods) {
        if (typeof toggle[m] === 'function') {
          try { toggle[m](); results[m] = 'called'; } catch (e) { results[m] = 'error: ' + e.message; }
        } else {
          results[m] = 'not a function';
        }
      }
      return results;
    })()`);
    await sleep(1500);
    console.log('方法3后状态:', JSON.stringify((await evaluate(sessionId, ws, getState)).result.value));

    // 方法4: 修改 Preferences 后刷新
    console.log('\n[方法4] 修改 Local State / Preferences 后刷新页面');
    const localStatePath = path.join(PROFILE, 'Local State');
    const prefsPath = path.join(PROFILE, 'Default', 'Preferences');
    const ls = JSON.parse(fs.readFileSync(localStatePath, 'utf8'));
    ls.extensions = ls.extensions || {};
    ls.extensions.ui = ls.extensions.ui || {};
    ls.extensions.ui.developer_mode = true;
    fs.writeFileSync(localStatePath, JSON.stringify(ls));
    const pref = JSON.parse(fs.readFileSync(prefsPath, 'utf8'));
    pref.extensions = pref.extensions || {};
    pref.extensions.ui = pref.extensions.ui || {};
    pref.extensions.ui.developer_mode = true;
    fs.writeFileSync(prefsPath, JSON.stringify(pref));
    await send(ws, 'Page.reload', { ignoreCache: true }, sessionId);
    await sleep(3000);
    console.log('方法4后状态:', JSON.stringify((await evaluate(sessionId, ws, getState)).result.value));

  } catch (e) {
    console.error('出错:', e.message || e);
  } finally {
    if (ws && ws.readyState === WebSocket.OPEN) ws.close();
  }
}

main();
