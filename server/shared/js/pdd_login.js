/**
 * 拼多多批发站自动登录探针（异步 IIFE）。
 *
 * 凭据来自 `window.__JZC_PDD_LOGIN__ = { phone, password }`，由 Electron 主进程
 * 在调用本脚本前写入（不把密码拼进脚本文本，避免出现在日志/崩溃栈里）。
 *
 * 流程：等表单渲染 → 填手机号/账号 → 填密码（若有密码框）→ 点「登录」
 * → 观察是否出现验证码/滑块。
 *
 * 设计取舍：
 * - **不硬编码某个站点的选择器**：拼多多登录页有手机号+密码、扫码、短信验证码
 *   多种形态，且 class 是编译产物。这里统一用「可见的候选输入框 + 语义特征」
 *   逐个尝试，并把结论回传给主进程。
 * - **填值必须走原生 setter**：登录框是 React 受控组件，直接 `el.value = x`
 *   不会触发 onChange，提交时读到的仍是空串。
 * - **只短信验证码时明确回 `smsOnly=true`** —— 自动登录无解，由上层提示人工登录，
 *   绝不假装成功（否则后面每个 SKU 都会在图搜处白等 30s）。
 *
 * 执行环境：页面主世界（Electron pddWindow），异步 IIFE 表达式。
 */
(() => { return new Promise(async (resolve) => {
  const out = {
    ok: false,
    reason: '',
    stage: 'init',
    filledPhone: false,
    filledPassword: false,
    submitted: false,
    hasPasswordField: false,
    /** 页面只有短信验证码（自动登录无解，需人工） */
    smsOnly: false,
    /** 出现滑块/安全校验（需人工过验证） */
    captcha: false,
    url: '',
    title: '',
    bodyHead: '',
  };

  const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
  const FORM_WAIT = 8000;
  const OBSERVE = 3000;

  const SMS_RE = /验证码|短信验证|获取验证码|动态码|校验码/;
  const CAPTCHA_RE = /滑块|安全验证|安全校验|请完成安全|拖动滑块|向右滑动/;
  const SUBMIT_RE = /登\s*录|立即登录|登录并|确定|提交|下一步|login/i;
  const PHONE_RE = /(手机|账号|帐户|用户名|phone|mobile|account|user|tel)/i;

  function isVisible(el) {
    try {
      const r = el.getBoundingClientRect();
      return !!(r && r.width > 0 && r.height > 0);
    } catch (_) {
      return false;
    }
  }

  /** React 受控组件赋值：走原型上的原生 setter，再派发 input/change。 */
  function setReactValue(el, value) {
    try {
      const proto = el.tagName === 'TEXTAREA'
        ? window.HTMLTextAreaElement.prototype
        : window.HTMLInputElement.prototype;
      const desc = Object.getOwnPropertyDescriptor(proto, 'value');
      if (desc && desc.set) desc.set.call(el, value);
      else el.value = value;
      el.dispatchEvent(new Event('input', { bubbles: true }));
      el.dispatchEvent(new Event('change', { bubbles: true }));
      return true;
    } catch (_) {
      try { el.value = value; return true; } catch (_e) { return false; }
    }
  }

  /** 找可见的账号输入框：type 为 tel/text/空 且语义命中（或退化为第一个可见文本框）。 */
  function findAccountInput() {
    let fallback = null;
    let nodes = [];
    try { nodes = Array.from(document.querySelectorAll('input')); } catch (_) { return null; }
    for (const el of nodes) {
      const t = String(el.type || '').toLowerCase();
      if (t === 'password' || t === 'file' || t === 'checkbox' || t === 'radio' || t === 'hidden') continue;
      if (t !== 'text' && t !== 'tel' && t !== 'number' && t !== '') continue;
      if (!isVisible(el)) continue;
      const hint = [el.name, el.id, el.placeholder, el.getAttribute && el.getAttribute('aria-label')]
        .filter(Boolean).join(' ');
      if (PHONE_RE.test(String(hint))) return el;
      if (!fallback) fallback = el;
    }
    return fallback;
  }

  function findPasswordInput() {
    let nodes = [];
    try { nodes = Array.from(document.querySelectorAll('input[type="password"]')); } catch (_) { return null; }
    for (const el of nodes) if (isVisible(el)) return el;
    return null;
  }

  /** 找「登录」提交按钮：button / a / 可点 div。 */
  function findSubmit() {
    let nodes = [];
    try {
      nodes = Array.from(document.querySelectorAll('button, a, [role="button"], input[type="submit"], div'));
    } catch (_) { return null; }
    for (const el of nodes) {
      if (!isVisible(el)) continue;
      const label = String(
        (el.innerText || el.textContent || el.value || el.getAttribute && el.getAttribute('value')) || ''
      ).trim();
      if (label.length > 0 && label.length <= 12 && SUBMIT_RE.test(label)) return el;
    }
    return null;
  }

  function clickLike(el) {
    let rect = { left: 0, top: 0, width: 0, height: 0 };
    try { rect = el.getBoundingClientRect(); } catch (_) {}
    const base = {
      bubbles: true, cancelable: true, composed: true, view: window,
      clientX: rect.left + rect.width / 2, clientY: rect.top + rect.height / 2,
      button: 0, buttons: 1,
    };
    const fire = (Ctor, type, extra) => {
      try { el.dispatchEvent(new Ctor(type, Object.assign({}, base, extra))); } catch (_) {
        try { el.dispatchEvent(new Event(type, base)); } catch (_e) {}
      }
    };
    fire(PointerEvent, 'pointerdown', {});
    fire(MouseEvent, 'mousedown', {});
    fire(PointerEvent, 'pointerup', { buttons: 0 });
    fire(MouseEvent, 'mouseup', { buttons: 0 });
    fire(MouseEvent, 'click', { buttons: 0 });
  }

  /** 轮询等待条件成立（MutationObserver + 超时）。 */
  function waitUntil(fn, timeoutMs) {
    return new Promise((done) => {
      let settled = false;
      let obs = null;
      const finish = (v) => {
        if (settled) return;
        settled = true;
        try { if (obs) obs.disconnect(); } catch (_) {}
        done(v);
      };
      let hit = false;
      try { hit = !!fn(); } catch (_) {}
      if (hit) { done(true); return; }
      obs = new MutationObserver(() => {
        let v = false;
        try { v = !!fn(); } catch (_) {}
        if (v) finish(true);
      });
      try {
        obs.observe(document.documentElement, { childList: true, subtree: true, attributes: true });
      } catch (_) {}
      setTimeout(() => {
        let v = false;
        try { v = !!fn(); } catch (_) {}
        finish(v);
      }, timeoutMs);
    });
  }

  function bodyText() {
    try {
      return String((document.body && (document.body.innerText || document.body.textContent)) || '');
    } catch (_) {
      return '';
    }
  }

  try {
    const creds = window.__JZC_PDD_LOGIN__ || {};
    const phone = String(creds.phone || '');
    const password = String(creds.password || '');
    out.url = String(location.href || '').slice(0, 300);
    out.title = String(document.title || '').slice(0, 120);

    if (!phone || !password) {
      out.reason = '未提供拼多多账号/密码（__JZC_PDD_LOGIN__ 缺失或不完整）';
      out.stage = 'no-credential';
      resolve(out);
      return;
    }

    // ① 等登录表单渲染（登录页是 SPA，进来时可能还没画完）
    const ready = await waitUntil(() => !!findAccountInput(), FORM_WAIT);
    if (!ready) {
      out.stage = 'form-not-found';
      out.bodyHead = bodyText().replace(/\s+/g, ' ').trim().slice(0, 200);
      out.reason = '登录页未渲染出账号输入框（页面结构变化或需要人工处理）';
      resolve(out);
      return;
    }

    // ② 填账号
    const account = findAccountInput();
    if (account) {
      out.filledPhone = setReactValue(account, phone);
    }

    // ③ 填密码（没有密码框 ⇒ 多为短信验证码登录，自动无解）
    const pwd = findPasswordInput();
    out.hasPasswordField = !!pwd;
    if (pwd) {
      out.filledPassword = setReactValue(pwd, password);
      await sleep(120);
    } else {
      out.smsOnly = SMS_RE.test(bodyText());
      out.stage = 'password-field-missing';
      out.bodyHead = bodyText().replace(/\s+/g, ' ').trim().slice(0, 200);
      out.reason = out.smsOnly
        ? '该登录页只支持短信验证码，无法自动登录（请在拼多多窗口人工登录一次，登录态会保留）'
        : '未找到密码输入框（可能需先切换「账号登录」或页面结构变化）';
      resolve(out);
      return;
    }

    if (!out.filledPhone || !out.filledPassword) {
      out.stage = 'fill-failed';
      out.reason = '账号/密码填充失败（受控组件赋值未生效）';
      resolve(out);
      return;
    }

    // ④ 勾上「我已阅读并同意…」之类的协议勾选框（登录页常见；不勾点登录没反应）
    try {
      const boxes = Array.from(document.querySelectorAll('input[type="checkbox"]'));
      for (const b of boxes) {
        if (!isVisible(b)) continue;
        if (!b.checked) {
          try { b.click(); } catch (_) {}
        }
      }
    } catch (_) {}

    // ⑤ 提交
    const submit = findSubmit();
    if (submit) {
      clickLike(submit);
      out.submitted = true;
    } else {
      // 退而求其次：在密码框里回车
      try {
        pwd.dispatchEvent(new KeyboardEvent('keydown', { key: 'Enter', keyCode: 13, bubbles: true }));
        pwd.dispatchEvent(new KeyboardEvent('keyup', { key: 'Enter', keyCode: 13, bubbles: true }));
        pwd.form && pwd.form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }));
        out.submitted = true;
      } catch (_) {}
    }

    // ⑥ 观察结果：出现验证码 / 滑块要如实回报
    const started = Date.now();
    while (Date.now() - started < OBSERVE) {
      const t = bodyText();
      if (CAPTCHA_RE.test(t)) { out.captcha = true; break; }
      if (SMS_RE.test(t)) { out.smsOnly = true; break; }
      await sleep(300);
    }
    out.bodyHead = bodyText().replace(/\s+/g, ' ').trim().slice(0, 200);
    out.url = String(location.href || '').slice(0, 300);

    if (out.captcha) {
      out.stage = 'captcha';
      out.reason = '登录页出现安全验证（滑块/校验），需人工在拼多多窗口完成一次';
      resolve(out);
      return;
    }
    if (out.smsOnly) {
      out.stage = 'sms-required';
      out.reason = '登录需要短信验证码，无法自动登录（请在拼多多窗口人工登录一次，登录态会保留）';
      resolve(out);
      return;
    }

    out.ok = true;
    out.stage = 'submitted';
    resolve(out);
  } catch (e) {
    out.reason = String((e && e.message) || e);
    out.stage = 'exception';
    resolve(out);
  } finally {
    // 凭据用完即清，避免长期驻留页面
    try { delete window.__JZC_PDD_LOGIN__; } catch (_) {}
  }
})})()
