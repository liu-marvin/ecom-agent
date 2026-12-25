/**
 * AI Product Tool - Electron 反检测脚本
 *
 * 在每次新文档加载时注入 main world，覆盖浏览器指纹维度。
 * 与 Rust CDP 方案中的 build_stealth_js 逻辑保持一致。
 */

(() => {
  'use strict';
  try {
    // 1) 隐藏 navigator.webdriver（Blink 自动化标记）
    Object.defineProperty(Navigator.prototype, 'webdriver', {
      get: () => undefined,
      configurable: true,
    });
    try { delete Navigator.prototype.webdriver; } catch (e) {}

    // 2) 补齐 window.chrome（真实 Chrome 才有的对象）
    const _chrome = {
      app: {
        isInstalled: false,
        InstallState: { DISABLED: 'disabled', INSTALLED: 'installed', NOT_INSTALLED: 'not_installed' },
        runningState: { CANNOT_RUN: 'cannot_run', READY_TO_RUN: 'ready_to_run', RUNNING: 'running' },
        getIsInstalled: () => false,
        getDetails: () => {},
        getRunningState: () => 'ready_to_run',
      },
      runtime: {
        connect: () => ({ postMessage() {}, onMessage: { addListener() {}, removeListener() {} }, onDisconnect: { addListener() {}, removeListener() {} } }),
        sendMessage: () => {},
        onMessage: { addListener() {}, removeListener() {}, hasListener() { return false; } },
        onConnect: { addListener() {}, removeListener() {} },
        lastError: null,
        id: undefined,
      },
      csi: () => {},
      loadTimes: () => {},
      webstore: { install: () => {}, onInstallStageChanged: { addListener() {} }, onDownloadProgress: { addListener() {} } },
    };
    Object.defineProperty(window, 'chrome', { value: _chrome, configurable: true, writable: false });

    // 3) navigator.plugins / mimeTypes
    const pluginData = [
      { name: 'Chrome PDF Plugin', desc: 'Portable Document Format', file: 'internal-pdf-viewer',
        mime: [{ type: 'application/pdf', suffixes: 'pdf', desc: 'Portable Document Format' }] },
      { name: 'Chrome PDF Viewer', desc: '', file: 'mhjfbmdgcfjbbpaeojklkcggdklkefnb',
        mime: [{ type: 'application/pdf', suffixes: 'pdf', desc: 'Portable Document Format' }] },
      { name: 'Native Client', desc: '', file: 'internal-nacl-plugin',
        mime: [{ type: 'application/x-nacl', suffixes: '', desc: 'Native Client Executable' },
               { type: 'application/x-pnacl', suffixes: '', desc: 'Portable Native Client Executable' }] },
    ];
    const allMimes = [];
    const plugins = pluginData.map((p) => {
      const mimes = p.mime.map((m) => {
        const mt = { type: m.type, suffixes: m.suffixes, description: m.desc, enabledPlugin: null, length: 0, item: () => null, namedItem: () => null };
        allMimes.push(mt);
        return mt;
      });
      const plugin = { name: p.name, filename: p.file + '.dll', description: p.desc, length: mimes.length, item: (i) => mimes[i] || null, namedItem: (n) => mimes.find((m) => m.type === n) || null };
      return plugin;
    });
    plugins.length = plugins.length;
    plugins.item = (i) => plugins[i] || null;
    plugins.namedItem = (n) => plugins.find((p) => p.name === n) || null;
    plugins.refresh = () => {};
    Object.defineProperty(Navigator.prototype, 'plugins', { get: () => plugins, configurable: true });
    Object.defineProperty(Navigator.prototype, 'mimeTypes', {
      get: () => {
        const mt = allMimes.slice();
        mt.length = mt.length;
        mt.item = (i) => mt[i] || null;
        mt.namedItem = (n) => mt.find((m) => m.type === n) || null;
        return mt;
      },
      configurable: true,
    });

    // 4) 语言 / 平台 / 厂商（与 macOS Chrome 一致）
    // 单数 language 与复数 languages 都要设：Ozon 前端部分读 navigator.language 单值、
    // 部分读 languages 数组，缺一都可能回落到英文/非俄语界面与币种。
    Object.defineProperty(Navigator.prototype, 'language', { get: () => 'ru-RU', configurable: true });
    Object.defineProperty(Navigator.prototype, 'languages', { get: () => ['ru-RU', 'ru', 'en-US', 'en'], configurable: true });
    Object.defineProperty(Navigator.prototype, 'platform', { get: () => 'MacIntel', configurable: true });
    Object.defineProperty(Navigator.prototype, 'vendor', { get: () => 'Google Inc.', configurable: true });

    // 5) 硬件指标
    const origHC = navigator.hardwareConcurrency;
    Object.defineProperty(Navigator.prototype, 'hardwareConcurrency', { get: () => (origHC && origHC >= 4 ? origHC : 8), configurable: true });
    Object.defineProperty(Navigator.prototype, 'deviceMemory', { get: () => 8, configurable: true });

    // 6) userAgentData
    try {
      if ('userAgentData' in navigator || navigator.userAgentData) {
        Object.defineProperty(Navigator.prototype, 'userAgentData', {
          get: () => ({
            brands: [
              { brand: 'Chromium', version: '126' },
              { brand: 'Google Chrome', version: '126' },
              { brand: 'Not:A-Brand', version: '99' },
            ],
            mobile: false,
            platform: 'macOS',
          }),
          configurable: true,
        });
      }
    } catch (e) {}

    // 7) 权限查询
    if (window.navigator.permissions && Permissions.prototype.query) {
      const origQuery = Permissions.prototype.query;
      Permissions.prototype.query = function (desc) {
        if (!desc || !desc.name) return origQuery.call(this, desc);
        if (desc.name === 'notifications') {
          return Promise.resolve({ name: 'notifications', state: Notification.permission, onchange: null });
        }
        if (['midi', 'midiSysex', 'camera', 'microphone', 'geolocation'].indexOf(desc.name) >= 0) {
          const state = desc.name === 'geolocation' ? 'prompt' : 'denied';
          return Promise.resolve({ name: desc.name, state: state, onchange: null });
        }
        return origQuery.call(this, desc);
      };
    }

    // 8) 清理 ChromeDriver 残留变量
    Object.getOwnPropertyNames(window).filter((p) => p.indexOf('cdc_') === 0).forEach((p) => {
      try { delete window[p]; } catch (e) {}
    });

    // 9) WebGL 渲染器/厂商伪装
    const injectWebGL = (proto) => {
      if (!proto || !proto.getParameter) return;
      const orig = proto.getParameter;
      proto.getParameter = function (pname) {
        const UNMASKED_VENDOR = 37445;
        const UNMASKED_RENDERER = 37446;
        if (pname === UNMASKED_VENDOR) return 'Google Inc. (NVIDIA)';
        if (pname === UNMASKED_RENDERER) return 'ANGLE (NVIDIA, NVIDIA GeForce GTX 1660 Direct3D11 vs_5_0 ps_5_0, D3D11)';
        return orig.call(this, pname);
      };
    };
    if (typeof WebGLRenderingContext !== 'undefined') injectWebGL(WebGLRenderingContext.prototype);
    if (typeof WebGL2RenderingContext !== 'undefined') injectWebGL(WebGL2RenderingContext.prototype);

    // 10) Canvas 轻量像素噪声
    const wrapCanvas = (proto) => {
      if (!proto) return;
      const origGet = proto.getImageData;
      proto.getImageData = function () {
        const img = origGet.apply(this, arguments);
        if (img && img.data) {
          for (let i = 0; i < img.data.length; i += 4) {
            img.data[i] += (Math.random() * 2 - 1) | 0;
            img.data[i + 1] += (Math.random() * 2 - 1) | 0;
            img.data[i + 2] += (Math.random() * 2 - 1) | 0;
          }
        }
        return img;
      };
      const origToData = proto.toDataURL;
      proto.toDataURL = function (type) {
        try {
          const c = document.createElement('canvas');
          c.width = this.width; c.height = this.height;
          const cx = c.getContext('2d');
          cx.drawImage(this, 0, 0);
          const img = cx.getImageData(0, 0, c.width, c.height);
          for (let i = 0; i < img.data.length; i += 4) {
            img.data[i] += (Math.random() * 2 - 1) | 0;
            img.data[i + 1] += (Math.random() * 2 - 1) | 0;
            img.data[i + 2] += (Math.random() * 2 - 1) | 0;
          }
          cx.putImageData(img, 0, 0);
          return origToData.apply(c, [type]);
        } catch (e) {
          return origToData.apply(this, [type]);
        }
      };
    };
    if (typeof HTMLCanvasElement !== 'undefined') wrapCanvas(HTMLCanvasElement.prototype);

    // 11) 标记已注入
    try { Object.defineProperty(window, '__ozonStealthApplied', { value: true, configurable: true }); } catch (e) {}
  } catch (e) {
    if (window.console) console.warn('[反检测] 注入异常:', e);
  }
})();
