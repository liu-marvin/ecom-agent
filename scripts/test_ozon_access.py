#!/usr/bin/env python3
# -*- coding: utf-8 -*-
"""
Ozon 反爬访问验证脚本（独立可运行，Python + Playwright）。

用途：
    验证本机浏览器能否正常访问 Ozon 分类页，不被反爬拦截。
    输出（1）页面标题；（2）页面上商品卡片数量。

为什么需要这个脚本：
    用户此前使用「Chrome for Testing」访问 Ozon 被风控拦截，
    页面显示俄语「Похоже, нет соединения」，浏览器顶部提示
    「Chrome 测试版 ... 仅适用于自动测试」。该提示条是 Chrome for Testing
    二进制自带的自动化标识，与 navigator.webdriver 一起会被风控识别。

本脚本的对应策略（与 Rust 后端 server/src/browser.rs 的修复对齐）：
    1) 优先使用本机「常规 Chrome」(channel="chrome")，而非 Chrome for Testing；
    2) 启动时覆盖 User-Agent 为真实 Windows 桌面 Chrome，视口 1920x1080，语言 ru-RU；
    3) 每次新文档创建时注入反检测脚本（add_init_script），覆盖
       navigator.webdriver / window.chrome / plugins / languages / platform /
       WebGL 渲染器等指纹维度；
    4) 访问后做一次轻量人类行为模拟（鼠标移动 + 滚动），降低机器特征；
    5) 若检测到拦截页标记，直接报错退出。

依赖（如缺失脚本会给出安装提示，不会崩溃）：
    pip install playwright
    python -m playwright install chromium

运行：
    python scripts/test_ozon_access.py
"""

import sys

# 目标分类页（大家电 / 家用电器）。带 __rr=1 走推荐排序。
OZON_URL = "https://www.ozon.ru/category/bytovaya-tehnika-10500/?__rr=1"

# 真实桌面 Chrome User-Agent（Windows），与 Ozon 俄罗斯站受众一致。
REAL_USER_AGENT = (
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36"
)

# 反检测注入脚本（与 Rust 后端 OZON_STEALTH_JS 对齐的 Python 版本）。
# 在每次新文档创建时执行，覆盖常见自动化指纹。
STEALTH_JS = r"""
() => {
  try {
    // 1) 隐藏 navigator.webdriver
    Object.defineProperty(Navigator.prototype, 'webdriver', { get: () => undefined, configurable: true });
  } catch (e) {}
  try {
    // 2) 补齐 window.chrome（真实 Chrome 才有完整对象）
    const _chrome = {
      app: { isInstalled: false, getIsInstalled: () => false, getDetails: () => {}, getRunningState: () => 'ready_to_run' },
      runtime: {},
      csi: () => {},
      loadTimes: () => {},
    };
    Object.defineProperty(window, 'chrome', { value: _chrome, configurable: true });
  } catch (e) {}
  try {
    // 3) 语言 / 平台 / 厂商 / 硬件指标
    Object.defineProperty(Navigator.prototype, 'languages', { get: () => ['ru-RU', 'ru', 'en-US', 'en'], configurable: true });
    Object.defineProperty(Navigator.prototype, 'platform', { get: () => 'Win32', configurable: true });
    Object.defineProperty(Navigator.prototype, 'vendor', { get: () => 'Google Inc.', configurable: true });
    Object.defineProperty(Navigator.prototype, 'hardwareConcurrency', { get: () => 8, configurable: true });
    Object.defineProperty(Navigator.prototype, 'deviceMemory', { get: () => 8, configurable: true });
  } catch (e) {}
  try {
    // 4) 权限查询：避免暴露自动化
    const orig = Permissions.prototype.query;
    Permissions.prototype.query = function (desc) {
      if (desc && desc.name === 'notifications') return Promise.resolve({ state: Notification.permission });
      return orig.call(this, desc);
    };
  } catch (e) {}
  try {
    // 5) WebGL 渲染器 / 厂商伪装
    const inject = (proto) => {
      if (!proto || !proto.getParameter) return;
      const o = proto.getParameter;
      proto.getParameter = function (p) {
        if (p === 37445) return 'Google Inc. (NVIDIA)';
        if (p === 37446) return 'ANGLE (NVIDIA, NVIDIA GeForce GTX 1660 Direct3D11 vs_5_0 ps_5_0, D3D11)';
        return o.call(this, p);
      };
    };
    if (window.WebGLRenderingContext) inject(WebGLRenderingContext.prototype);
    if (window.WebGL2RenderingContext) inject(WebGL2RenderingContext.prototype);
  } catch (e) {}
}
"""

# Ozon 风控拦截页常见俄语 / 英文标记。
BLOCK_MARKERS = [
    "Похоже, нет соединения",
    "Доступ ограничен",
    "нет соединения",
    "automated access",
    "access denied",
]

# 商品卡片候选选择器（按优先级尝试）。
PRODUCT_SELECTORS = [
    "#contentScrollPaginator a[href*='/product/']",
    "a[href*='/product/']",
]


def check_dependencies() -> None:
    """检查 Playwright 是否可用；缺失时给出安装提示并以非零码退出。"""
    try:
        import playwright  # noqa: F401
    except ImportError:
        print("错误：未检测到 Playwright 依赖。请先执行以下命令安装：")
        print("    pip install playwright")
        print("    python -m playwright install chromium")
        sys.exit(1)


def launch_browser(page_obj):
    """占位：保持接口清晰（实际启动逻辑见 main）。"""
    return page_obj


def main() -> None:
    check_dependencies()
    # 延迟导入，确保依赖检查失败时不会触发 ImportError 堆栈。
    from playwright.sync_api import sync_playwright

    try:
        pw = sync_playwright().start()

        # 1) 优先启动本机常规 Chrome（channel="chrome"），避免 Chrome for Testing 的测试版提示条。
        try:
            browser = pw.chromium.launch(channel="chrome", headless=False)
            print("[浏览器] 已使用本机常规 Chrome（channel=chrome），不含测试版标识")
        except Exception as exc:  # 找不到常规 Chrome 时回退到 Playwright 自带 Chromium
            print("[浏览器] 常规 Chrome 启动失败：%s" % exc)
            print("[浏览器] 回退到 Playwright 自带 Chromium（注意：自动化特征可能更强）")
            browser = pw.chromium.launch(headless=False)

        # 2) 新建上下文：覆盖 UA / 视口 / 语言，并注入反检测脚本。
        context = browser.new_context(
            user_agent=REAL_USER_AGENT,
            viewport={"width": 1920, "height": 1080},
            locale="ru-RU",
        )
        context.add_init_script(STEALTH_JS)
        page = context.new_page()

        # 3) 访问目标页。
        print("[访问] 正在打开：%s" % OZON_URL)
        page.goto(OZON_URL, wait_until="domcontentloaded", timeout=60000)

        # 4) 轻量人类行为模拟：鼠标移动 + 滚动，降低机器特征。
        page.mouse.move(400, 300)
        page.wait_for_timeout(300)
        page.mouse.wheel(0, 400)
        page.wait_for_timeout(1500)

        # 5) 输出页面标题。
        title = page.title()
        print("[结果] 页面标题：%s" % title)

        # 6) 检测是否被风控拦截。
        try:
            body_text = page.inner_text("body") or ""
        except Exception:
            body_text = ""
        for marker in BLOCK_MARKERS:
            if marker.lower() in body_text.lower():
                print("[错误] 检测到 Ozon 拦截页标记：%s" % marker)
                browser.close()
                pw.stop()
                sys.exit(2)

        # 7) 统计商品卡片数量（按候选选择器依次尝试）。
        count = 0
        used_selector = ""
        for sel in PRODUCT_SELECTORS:
            try:
                els = page.query_selector_all(sel)
            except Exception as exc:
                print("[警告] 选择器 %s 查询失败：%s" % (sel, exc))
                continue
            if els:
                count = len(els)
                used_selector = sel
                break
        print("[结果] 商品卡片数量：%d（选择器：%s）" % (count, used_selector))

        browser.close()
        pw.stop()
    except Exception as exc:
        print("[错误] 访问过程中出现异常：%s" % exc)
        sys.exit(3)


if __name__ == "__main__":
    main()
