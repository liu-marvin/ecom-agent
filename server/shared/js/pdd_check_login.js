/**
 * 拼多多批发站「登录态」判定探针（同步 IIFE）。
 *
 * 用途：
 * - Rust 侧在开窗后先跑一次，决定「是否需要先登录」；
 * - Electron 侧用 `loginHref` 决定跳到哪个登录页（不硬编码登录地址，
 *   拼多多的登录入口随站点版本变化，直接读页面上的「登录/注册」链接最稳）。
 *
 * 判据来自实机首页（pifa.pinduoduo.com）观察，勿凭猜测改：
 * - 未登录（游客）：正文出现「游客身份」「欢迎来到拼多多批发，请先登录/注册」，
 *   头部有「登录/注册」链接，右侧是「Hi~ 欢迎来到拼多多批发！」卡片；
 * - 已登录：上述文案消失，出现用户名 / 我的订单 / 退出登录 等登录态标记。
 *
 * 注意：图搜结果页在**未登录**时会跳 `mms.pinduoduo.com/login/sso`，
 * 那种情况由 Rust 侧 `is_login_wall()` 单独识别；本探针只负责「当前页是否已有登录态」。
 *
 * 执行环境：页面主世界（Electron pddWindow），同步 IIFE 表达式。
 */
(() => {
  const out = {
    url: '',
    host: '',
    title: '',
    bodyLen: 0,
    bodyHead: '',
    /** 是否在拼多多域名上（否则说明页面被重定向走了） */
    onPdd: false,
    /** 当前是否被判定为「游客/未登录」 */
    guest: false,
    /** 当前是否已登录（guest=false 且不在登录页） */
    loggedIn: false,
    /** 页面上是否存在「登录/注册」入口（未登录时用来跳转） */
    hasLoginLink: false,
    loginHref: '',
    loginText: '',
    /** 页面上是否有密码框（有 ⇒ 可自动填表；无 ⇒ 多半是短信验证码登录，需人工） */
    hasPasswordField: false,
    /** 页面是否出现「验证码」相关文案 */
    hasSmsCode: false,
    /** 当前是否停在登录页（登录页 loggedIn 恒 false，轮询判据必须用它排除） */
    onLoginPage: false,
    /** 命中游客判据的具体文案/原因，进日志便于分诊 */
    guestReason: '',
  };

  // 只认「明确指向未登录」的标记。
  // 历史故障（2026-11-09）：旧判据含「欢迎来到拼多多批发」「Hi~ 欢迎来到」，
  // 这两句是站点通用欢迎语，已登录页也可能残留 —— 一旦命中就把整条拼多多
  // 通道误杀成「游客态」，所有 SKU 一次图搜都不发（表现为完全不执行采集）。
  // 「请先登录/注册」「游客身份」「登录/注册入口」才是可靠的游客证据。
  const GUEST_RE = /游客身份|请先\s*登录|请先登录|登录\s*\/\s*注册/;
  const USER_RE = /退出登录|退出登陆|我的订单|我的收藏|个人中心|我的足迹|已登录|我的店铺/;
  const LOGIN_TEXT_RE = /登录|注册|请登录/;
  const SMS_RE = /验证码|短信验证|获取验证码|动态码|校验码/;

  let text = '';
  try {
    text = String(
      (document.body && (document.body.innerText || document.body.textContent)) || ''
    );
  } catch (_) {}

  try { out.url = String(location.href || '').slice(0, 300); } catch (_) {}
  try { out.host = String(location.hostname || ''); } catch (_) {}
  try { out.title = String(document.title || '').slice(0, 120); } catch (_) {}
  out.bodyLen = text.length;
  out.bodyHead = text.replace(/\s+/g, ' ').trim().slice(0, 200);
  out.onPdd = /pinduoduo\.com|yangkeduo\.com/i.test(out.host);

  out.hasSmsCode = SMS_RE.test(text);

  // 登录态标记（用户名 / 我的订单 / 退出登录 等）
  let userMarker = USER_RE.test(text);
  try {
    if (!userMarker) {
      userMarker = !!document.querySelector(
        '[class*="user-name"],[class*="userName"],[class*="nickname"],[class*="nickName"],[class*="user-info"],[class*="userInfo"]'
      );
    }
  } catch (_) {}
  out.userMarker = userMarker;

  try {
    out.hasPasswordField = !!document.querySelector('input[type="password"]');
  } catch (_) {}

  // 找「登录/注册」入口：优先文案命中，其次 href 含 login
  try {
    const links = Array.from(document.querySelectorAll('a'));
    for (const a of links) {
      const label = String(a.innerText || a.textContent || '').trim();
      const href = String(a.getAttribute('href') || '');
      const hit = (label.length > 0 && label.length <= 12 && LOGIN_TEXT_RE.test(label))
        || (href && /login|passport/i.test(href));
      if (!hit) continue;
      let abs = '';
      try {
        abs = new URL(href, location.href).href;
      } catch (_) {
        abs = href;
      }
      if (!abs) continue;
      out.hasLoginLink = true;
      out.loginHref = abs.slice(0, 300);
      out.loginText = label.slice(0, 12);
      break;
    }
  } catch (_) {}

  // 判定顺序：先算用户标记 / 登录入口，再定游客与登录结论。
  // 用户标记是**反证**：只要页面出现「我的订单 / 退出登录 / 用户名」等登录态标记，
  // 即便欢迎 banner 里残留「登录」字样，也一律按已登录处理 —— 绝不误杀整条通道。
  const onLoginPage = /\/login|login\/sso|passport|passport\.pinduoduo/i.test(out.url);
  out.onLoginPage = onLoginPage;

  const guestText = (String(text).match(GUEST_RE) || [''])[0];
  // 只有「明确的游客文案」才是可靠证据。
  // ① 登录页本身带「登录/注册」字样，必须排除：否则 guest=true 会让人工登录
  //    轮询里的 !guest 判据永远不成立，180s 必然空转到超时。
  // ② 不能用「页面有登录/注册入口」兜底判游客：已登录页也可能残留隐藏的
  //    「商家登录」等链接，那样会把正常登录态反复判成 Guest、无限引导登录。
  // ③ userMarker 是反证：命中登录态标记时，即便文案里带「登录」也按已登录。
  if (!out.userMarker && !onLoginPage && guestText) {
    out.guest = true;
    out.guestReason = guestText;
  }
  // 登录页上 loggedIn 恒 false：人工登录轮询必须同时看 url / guest / 用户标记，
  // 不能单靠本字段，否则「登录成功但页面尚未跳走」会被永远判成未登录。
  // userMarker 只作加速信号，不再作为放行的必要条件 —— 站点改版改掉「我的订单」
  // 等文案时，已登录页仍须放行，不能反过来触发无限引导。
  out.loggedIn = out.onPdd && !onLoginPage && !out.guest;

  return out;
})()
