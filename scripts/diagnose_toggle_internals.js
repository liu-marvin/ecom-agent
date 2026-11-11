/**
 * 诊断脚本：探测 <cr-toggle id="devMode"> 的内部 Shadow DOM 结构，找出真正可点击的元素。
 */
const { spawn } = require('child_process');
const fs = require('fs');
const http = require('http');
const WebSocket = require('ws');
const path = require('path');

const CHROME = '/Applications/Google Chrome.app/Contents/MacOS/Google Chrome';
const EXT = path.resolve(__dirname, '../maozi-plugin-3.0.9');
const PROFILE = '/tmp/diagnose-toggle-profile';
const PORT = '9348';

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
  await sleep(5000);

  let ws;
  try {
    const version = await httpGet(`http://127.0.0.1:${PORT}/json/version`);
    ws = new WebSocket(version.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => { ws.on('open', resolve); ws.on('error', reject); });

    const target = await send(ws, 'Target.createTarget', { url: 'chrome://extensions' });
    const attached = await send(ws, 'Target.attachToTarget', { targetId: target.targetId, flatten: true });
    const sessionId = attached.sessionId;
    await send(ws, 'Runtime.enable', {}, sessionId);
    await sleep(2000);

    const probe = await evaluate(sessionId, ws, `(() => {
      const results = [];
      try {
        const manager = document.querySelector('extensions-manager');
        const toolbar = manager && manager.shadowRoot && manager.shadowRoot.querySelector('extensions-toolbar');
        const toggle = toolbar && toolbar.shadowRoot && toolbar.shadowRoot.querySelector('#devMode');
        results.push({
          managerFound: !!manager,
          toolbarFound: !!toolbar,
          toggleFound: !!toggle,
          toggleTag: toggle ? toggle.tagName : null,
          toggleHTML: toggle ? toggle.outerHTML.slice(0, 800) : null,
          toggleHasShadow: !!(toggle && toggle.shadowRoot),
          toggleAriaPressed: toggle ? toggle.getAttribute('aria-pressed') : null,
          toggleChecked: toggle ? toggle.checked : null,
        });

        if (toggle && toggle.shadowRoot) {
          results.push({
            strategy: 'toggle-shadow-html',
            html: toggle.shadowRoot.innerHTML.slice(0, 1500),
            text: toggle.shadowRoot.textContent.slice(0, 300),
          });
          const internals = Array.from(toggle.shadowRoot.querySelectorAll('*'));
          results.push({
            strategy: 'toggle-internals',
            count: internals.length,
            details: internals.slice(0, 20).map(el => ({
              tag: el.tagName,
              id: el.id,
              role: el.getAttribute('role'),
              type: el.getAttribute('type'),
              ariaPressed: el.getAttribute('aria-pressed'),
              checked: el.checked,
              outerHTML: el.outerHTML.slice(0, 300)
            }))
          });
        }

        // 尝试找到 cr-toggle 内部可点击元素并点击
        if (toggle) {
          let internalClickable = toggle.shadowRoot && (toggle.shadowRoot.querySelector('button, input, [role="button"]') || toggle.shadowRoot.querySelector('#knob, .knob'));
          if (!internalClickable) internalClickable = toggle.querySelector('button, input');
          results.push({
            strategy: 'internal-clickable',
            found: !!internalClickable,
            tag: internalClickable ? internalClickable.tagName : null,
            html: internalClickable ? internalClickable.outerHTML.slice(0, 500) : null
          });
        }
      } catch (e) {
        results.push({ error: String(e) });
      }
      return results;
    })()`);

    console.log(JSON.stringify(probe.result.value, null, 2));
  } catch (e) {
    console.error('出错:', e.message || e);
  } finally {
    if (ws && ws.readyState === WebSocket.OPEN) ws.close();
  }
}

main();
