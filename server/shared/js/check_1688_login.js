
(() => {
  const u = (location.href || '').toLowerCase();
  if (u.includes('login') || u.includes('passport') || u.includes('1688.com/login')) return true;
  const loginEl = document.querySelector('form[class*="login"], .login-container, #login, .mod-login, .login-box, iframe[src*="login"]');
  if (loginEl) return true;
  return false;
})()
