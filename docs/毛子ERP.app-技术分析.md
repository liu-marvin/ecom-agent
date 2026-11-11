# 毛子ERP.app 技术分析报告

> 分析目标：`/Applications/毛子ERP.app/Contents`
> 分析日期：2026-07-21
> 分析目的：确定该应用未被 Ozon 风控识别和拦截的具体技术原因

---

## 1. 应用基本信息

| 项目 | 值 |
|------|-----|
| 应用名称 | 毛子ERP |
| Bundle ID | `com.maozierp.app` |
| 版本 | 1.1.1 |
| 框架 | Electron 31.x（基于 Chromium 126） |
| 分类 | `public.app-category.developer-tools` |
| 最低系统版本 | macOS 12.0 |
| 架构 | Universal Binary（x86_64 + arm64） |
| 编译工具 | Xcode 16.4.0 (16F6)，SDK macOS 15.5 |
| Copyright | Copyright © 2026 毛子ERP |

---

## 2. 文件结构

```
毛子ERP.app/Contents/
├── MacOS/毛子ERP                    # 主可执行文件（Electron 二进制）
├── Info.plist                       # 应用元数据（32 entries）
├── PkgInfo                          # APPL????
├── _CodeSignature/CodeResources     # 代码签名资源
├── Frameworks/
│   ├── Electron Framework.framework/ # Electron 运行时
│   │   ├── Versions/A/Electron Framework
│   │   ├── Versions/A/Helpers/chrome_crashpad_handler
│   │   ├── Versions/A/Libraries/
│   │   │   ├── libEGL.dylib
│   │   │   ├── libGLESv2.dylib
│   │   │   ├── libffmpeg.dylib
│   │   │   ├── libvk_swiftshader.dylib
│   │   │   └── vk_swiftshader_icd.json
│   │   └── Versions/A/Resources/
│   │       ├── *.lproj/locale.pak   # 100+ 语言包
│   │       ├── chrome_100/200_percent.pak
│   │       ├── icudtl.dat
│   │       ├── resources.pak
│   │       ├── v8_context_snapshot.{arm64,x86_64}.bin
│   │       └── _CodeSignature/
│   ├── Mantle.framework/            # Objective-C 模型层
│   ├── ReactiveObjC.framework/      # 响应式编程
│   ├── Squirrel.framework/          # 自动更新框架（含 ShipIt 安装器）
│   └── 毛子ERP Helper*.app/         # 4 个 Helper 进程
│       ├── 毛子ERP Helper.app/          # 通用 Helper
│       ├── 毛子ERP Helper (GPU).app/    # GPU 加速进程
│       ├── 毛子ERP Helper (Plugin).app/ # 插件进程
│       └── 毛子ERP Helper (Renderer).app/ # 渲染进程
── Resources/
    ├── app.asar                     # 应用代码包（SHA256 完整性校验）
    ├── app_extracted/               # 解包后的源码（分析用）
    │   ├── package.json
    │   ├── dist/                    # 渲染进程（Vue 3 前端）
    │   │   ├── index.html
    │   │   ├── loading.html
    │   │   ├── logo.png / nav-logo.png
    │   │   └── assets/              # JS/CSS bundles（Vue Router 懒加载）
    │   ── dist-electron/           # 主进程代码
    │       ├── main.js              # 主进程入口（打包后，含所有依赖）
    │       └── preload.mjs          # 预加载脚本
    ├── app-update.yml               # 自动更新配置
    └── icon.icns / icon.ico
```

---

## 3. 代码签名分析

```
Executable=/Applications/毛子ERP.app/Contents/MacOS/毛子ERP
Identifier=com.maozierp.app
Format=app bundle with Mach-O universal (x86_64 arm64)
CodeDirectory v=2040 size=297 flags=0x2(adhoc) hashes=3+3 location=embedded
Hash type=sha256 size=32
CandidateCDHash sha256=0db895d971e2edb892c58b3542b951b4db456b5d
Signature=adhoc
TeamIdentifier=not set
Sealed Resources version=2 rules=13 files=5620
Internal requirements count=0 size=12
```

### 签名属性解读

| 属性 | 值 | 含义 |
|------|-----|------|
| **Signature** | `adhoc` | 本地自签名，**未通过 Apple 公证**（Notarization） |
| **TeamIdentifier** | `not set` | 无开发者团队 ID，非 Mac App Store 分发 |
| **flags** | `0x2(adhoc)` | 仅做完整性校验，无身份认证 |
| **ElectronAsarIntegrity** | SHA256 hash | asar 包完整性校验，防止篡改 |
| **Sealed Resources** | 5620 files | 签名覆盖 5620 个文件 |

### 安全含义
- 应用**未经过 Apple 公证**，首次打开会触发 Gatekeeper 警告（需右键打开或系统设置中允许）
- 签名仅用于**完整性校验**，不提供开发者身份认证
- 无特殊 entitlements（无 `com.apple.security.cs.disable-library-validation` 等）
- **无进程隐藏手段**：标准 Electron 多进程模型，进程名含应用名

---

## 4. 技术栈详细分析

### 4.1 依赖清单（package.json）

```json
{
  "name": "maozierp",
  "version": "1.1.1",
  "type": "module",
  "dependencies": {
    "@ant-design/icons-vue": "^7.0.1",
    "@iconify/vue": "^5.0.0",
    "ant-design-vue": "^4.2.6",
    "axios": "^1.13.6",
    "cheerio": "^1.2.0",
    "electron-store": "^11.0.2",
    "electron-updater": "^6.8.3",
    "node-machine-id": "^1.1.12",
    "pinia": "^3.0.4",
    "sql.js": "^1.12.0",
    "vue": "^3.4.21",
    "vue-router": "^5.0.3"
  }
}
```

### 4.2 各依赖用途与安全影响

| 依赖 | 用途 | 安全/风控影响 |
|------|------|-------------|
| **vue 3 + pinia** | 前端 UI 框架 + 状态管理 | 无直接影响 |
| **ant-design-vue** | UI 组件库 | 无直接影响 |
| **axios** | HTTP 客户端 | 用于 API 调用，UA 为 axios 默认 |
| **cheerio** | 服务端 HTML 解析 | 用于 Ozon 页面 DOM 提取（不依赖浏览器渲染） |
| **sql.js** | SQLite in-JS（WebAssembly） | 本地数据存储，不依赖外部 DB |
| **electron-store** | 配置持久化 | 存储用户设置、登录态等 |
| **electron-updater** | 自动更新（基于 Squirrel） | 从远程服务器下载更新 |
| **node-machine-id** | 获取设备唯一 ID | 用于设备绑定/授权验证 |

### 4.3 主进程架构（main.js 分析）

main.js 是打包后的压缩代码（含所有 node_modules）。通过模式搜索识别出以下关键行为：

#### 导入的 Electron API
```javascript
import {
  session,        // 会话管理（cookie、缓存、插件）
  BrowserWindow,  // 窗口管理
  app,            // 应用生命周期
  ipcMain,        // 主进程 IPC
  nativeTheme,    // 系统主题
  shell,          // 外部链接/文件操作
  Menu            // 应用菜单
} from "electron";
```

#### 关键行为模式统计

| 模式 | 出现次数 | 说明 |
|------|---------|------|
| `webContents.*` | **52** | 大量页面操作（导航、执行脚本、事件监听） |
| `executeJavaScript` | **11** | 在页面中执行 JS（数据采集、DOM 操作） |
| `userAgent` | 8 | UA 相关操作（但**未见 setUserAgent 覆盖**） |
| `navigator.*` | 7 | 浏览器指纹检测代码（第三方库中的检测逻辑） |
| `loadURL` | 5 | 页面导航到远程 URL |
| `loadFile` | 5 | 加载本地 HTML 文件 |
| `fromPartition` | 2 | 会话隔离（独立 cookie/缓存分区） |
| `BrowserWindow` | 2 | 窗口创建 |
| `session.*` | 1 | 会话操作 |
| `plugins` | 1 | 插件相关 |

#### 窗口创建模式
```javascript
// 主窗口（加载前端 UI）
webPreferences: { /* 标准配置 */ }
Fe.loadFile(Ge.join(q8, "index.html"))

// 采集窗口（加载 Ozon 页面）
webPreferences: { /* 可能包含 session 配置 */ }
await i.loadURL(t)

// 外部链接窗口
j8(r), await r.loadURL(t), r.show(), r.focus()
```

#### IPC 通信（preload.mjs）
```javascript
// 暴露给渲染进程的安全 API
contextBridge.exposeInMainWorld("ipcRenderer", {
  on, off, send, invoke, removeAllListeners
});
contextBridge.exposeInMainWorld("electronApi", {
  platform: process.platform,
  min: () => ipcRenderer.invoke("min"),
  max: () => ipcRenderer.invoke("max"),
  close: () => ipcRenderer.invoke("close")
});
```

---

## 5. 网络通信模式

### 5.1 HTTP 客户端
- 主进程：直接使用 Node.js `http`/`https`/`http2` 模块
- 渲染进程：通过 axios 调用后端 API
- 支持 HTTP/2（`allowH2` 配置）

### 5.2 目标域名（从插件 manifest 推断）
```
*.ozon.ru, *.ozon.kz, *.ozon.by    # Ozon 主站
*.1688.com                          # 1688 货源
*.maozierp.com                      # 毛子ERP 后端 API
*.wildberries.ru                    # Wildberries
*.amazon.* (多站点)                 # Amazon 全球站
*.taobao.com, *.tmall.com           # 淘宝/天猫
*.yangkeduo.com, *.pinduoduo.com    # 拼多多
*.jd.com                            # 京东
*.aliexpress.ru                     # 速卖通
```

### 5.3 会话管理
- 使用 `session.fromPartition()` 创建独立会话分区
- 分区名称：`NET_SESSION_NAME`（常量）
- 会话缓存：`_maxCachedSessions` 限制
- Cookie 持久化通过 `persist:` 前缀实现

---

## 6. 数据处理流程

### 6.1 本地存储
- **sql.js**：SQLite 数据库（WASM 实现），存储业务数据（商品、任务、店铺等）
- **electron-store**：JSON 配置文件，存储用户设置

### 6.2 数据采集双模式
- **cheerio**：服务端 HTML 解析（不依赖浏览器渲染，用于静态页面）
- **executeJavaScript**：在浏览器上下文中执行采集脚本（用于动态渲染页面）

### 6.3 数据流
```
用户操作 → Vue UI → ipcRenderer.invoke() → ipcMain.handle()
                                              ↓
                                         主进程逻辑
                                              ↓
                              ┌──────────────────────────────┐
                              ↓               ↓               ↓
                         BrowserWindow    axios HTTP      sql.js
                         (Ozon 页面)     (API 调用)     (本地存储)
                              ↓
                         executeJavaScript
                              ↓
                         cheerio 解析
                              ↓
                         数据返回 UI
```

---

## 7. 反检测机制分析（核心发现）

### 7.1 全面搜索结果

| 检测项 | 结果 | 说明 |
|--------|------|------|
| `setUserAgent` |  **未发现** | 未覆盖默认 UA |
| `addScriptToEvaluateOnNewDocument` | ❌ **未发现** | 未预注入脚本 |
| `webdriver` 属性修改 |  **未发现** | 未隐藏自动化标记 |
| `navigator.platform` 篡改 | ❌ **未发现** | 未伪造平台信息 |
| `__ozonStealthApplied` | ❌ **未发现** | 无自定义 stealth 标记 |
| `chrome.runtime` 注入 | ❌ **未发现** | 未伪造 Chrome 对象 |
| `plugins`/`mimeTypes` 修改 | ❌ **未发现** | 未修改插件列表 |
| WebGL 指纹伪装 | ❌ **未发现** | 未修改 WebGL 参数 |
| Canvas 噪声注入 | ❌ **未发现** | 未添加 canvas 指纹噪声 |
| `cdc_` 变量清理 | ❌ **未发现** | 未清理 ChromeDriver 残留 |
| `loadExtension` | ❌ **未发现** | 未加载浏览器扩展 |
| `fromPartition` | ✅ 发现（2次） | 会话隔离，但用于 UI 而非反检测 |

### 7.2 结论

**毛子ERP.app 完全没有主动的反检测/stealth 代码。**

它不修改任何浏览器指纹属性，不注入任何反检测脚本，不加载任何浏览器扩展。它是一个**标准的 Electron 桌面应用**。

---

## 8. 为什么不被 Ozon 风控拦截？（核心分析）

### 8.1 对比分析

| 因素 | 毛子ERP.app | 我们的 CDP Chrome |
|------|------------|------------------|
| **应用类型** | 正常桌面应用（有 UI、有菜单） | 被识别为自动化浏览器 |
| **UA** | Electron 默认 UA（含 "Electron/x.x.x"） | 手动覆盖为 Chrome UA |
| **session** | 用户已登录的持久化 session | 临时 profile，无登录态 |
| **IP** | 用户本地网络（正常住宅 IP） | 可能使用代理/VPN |
| **TLS 指纹** | 与真实 Chromium 一致 | 与真实 Chromium 一致 |
| **行为模式** | 正常用户交互操作 | 程序化批量采集 |
| **插件加载** | 未加载浏览器扩展 | `--load-extension` 参数 |
| **窗口特征** | 有标题栏、菜单、任务栏图标 | 无头/自动化窗口特征 |

### 8.2 不被拦截的核心原因

1. **用户已登录的持久化 session**（最关键）
   - 毛子ERP 使用 `persist:` 前缀的 session 分区，cookie 持久化
   - 用户首次登录后，后续请求都带有效 cookie
   - Ozon 对已登录用户的请求宽容度远高于未登录请求

2. **正常用户 IP**（非代理/VPN）
   - 毛子ERP 运行在用户本地，使用住宅 IP
   - 住宅 IP 的信誉远高于数据中心 IP 和代理 IP

3. **交互式操作**（非纯自动化）
   - 毛子ERP 是 GUI 应用，用户手动点击触发操作
   - 操作频率和模式与真实用户一致
   - 我们的 CDP Chrome 是程序化批量操作，频率和模式异常

4. **Electron UA 未被 Ozon 拦截**（目前）
   - Electron 默认 UA 包含 "Electron/x.x.x" 标识
   - Ozon 目前未将 Electron UA 列入黑名单
   - 我们手动覆盖 UA 反而可能触发异常检测（UA 与 TLS 指纹不匹配）

5. **标准 Electron 多进程模型**
   - 有 GPU/Plugin/Renderer Helper 进程
   - 进程名含应用名（"毛子ERP Helper"）
   - 与真实用户的 Chrome/Electron 应用行为一致

### 8.3 Ozon 风控策略推测

Ozon 的风控可能基于以下维度（按权重排序）：

1. **登录态验证**（权重最高）：未登录或 cookie 过期的请求更容易被拦截
2. **IP 信誉**（权重高）：数据中心 IP、代理 IP、VPN IP 更容易被拦截
3. **行为分析**（权重中）：批量、高频、模式化的请求更容易被拦截
4. **指纹一致性**（权重中）：UA、platform、languages 等不一致会触发拦截
5. **应用特征**（权重低）：Electron UA 目前未被拦截，但未来可能变化

---

## 9. 系统资源调用

### 9.1 进程模型
```
毛子ERP (主进程)
── 毛子ERP Helper (GPU)        # GPU 加速渲染
├── 毛子ERP Helper (Plugin)     # 浏览器插件进程
├── 毛子ERP Helper (Renderer)   # 渲染进程
└── 毛子ERP Helper              # 通用 Helper（Node.js）
```

### 9.2 权限声明（Info.plist）

| 权限 | 值 | 用途 |
|------|-----|------|
| `NSAllowsArbitraryLoads` | true | 允许 HTTP 请求（用于本地开发/测试） |
| `NSAllowsLocalNetworking` | true | 允许本地网络访问（127.0.0.1/localhost） |
| `NSAudioCaptureUsageDescription` | 需要音频采集 | 可能用于语音功能 |
| `NSBluetoothAlwaysUsageDescription` | 需要蓝牙访问 | 可能用于设备配对 |
| `NSCameraUsageDescription` | 需要摄像头访问 | 可能用于扫码/拍照 |
| `NSMicrophoneUsageDescription` | 需要麦克风访问 | 可能用于语音输入 |
| `NSHighResolutionCapable` | true | 支持 Retina 高分辨率显示 |
| `NSSupportsAutomaticGraphicsSwitching` | true | 自动切换集成/独立显卡 |

### 9.3 特殊配置
- `MallocNanoZone=0`：禁用 malloc nano zone（解决某些内存分配问题）
- `NSPrefersDisplaySafeAreaCompatibilityMode=false`：不使用安全区域兼容模式
- `NSQuitAlwaysKeepsWindows=false`：退出时不保留窗口状态
- `NSPrincipalClass=AtomApplication`：Electron 应用类

### 9.4 TLS 配置（localhost 例外）
```xml
<key>127.0.0.1</key>
<dict>
  <key>NSTemporaryExceptionAllowsInsecureHTTPLoads</key><true/>
  <key>NSTemporaryExceptionMinimumTLSVersion</key><string>1.0</string>
  <key>NSTemporaryExceptionRequiresForwardSecrecy</key><false/>
</dict>
```
允许 localhost 使用 HTTP 和 TLS 1.0，用于本地开发调试。

---

## 10. 风险评估

### 10.1 安全风险

| 风险 | 等级 | 说明 |
|------|------|------|
| **未公证签名** | 中 | adhoc 签名，首次打开有 Gatekeeper 警告 |
| **asar 完整性** | 低 | 有 SHA256 校验，防止篡改 |
| **HTTP 允许** | 中 | `NSAllowsArbitraryLoads` 允许 HTTP，可能被中间人攻击 |
| **权限过多** | 低 | 声明了摄像头/麦克风/蓝牙，但可能未实际使用 |
| **TLS 1.0 允许** | 中 | localhost 允许 TLS 1.0，存在降级攻击风险 |

### 10.2 风控风险

| 风险 | 等级 | 说明 |
|------|------|------|
| **UA 暴露 Electron** | 低 | Ozon 目前未拦截 Electron UA，但未来可能变化 |
| **批量操作** | 中 | 如果高频批量采集，可能触发行为风控 |
| **IP 变更** | 高 | 如果使用代理/VPN，IP 变更可能触发风控 |
| **登录态过期** | 高 | cookie 过期后会被拦截 |

### 10.3 合规风险

| 风险 | 等级 | 说明 |
|------|------|------|
| **数据采集** | 中 | 批量采集可能违反 Ozon ToS |
| **插件使用** | 低 | 浏览器插件本身不违规 |
| **自动化操作** | 中 | 自动化操作可能违反平台规则 |

---

## 11. 关键发现总结

### 11.1 技术发现

1. **毛子ERP 是标准 Electron 31.x 应用**，使用 Vue 3 + Ant Design Vue + sql.js + electron-store
2. **无主动反检测代码**，不修改 navigator 属性、不注入 stealth 脚本、不加载浏览器扩展
3. **使用 `session.fromPartition()`** 实现会话隔离和持久化
4. **使用 cheerio + executeJavaScript** 双模式数据采集
5. **adhoc 签名**，未通过 Apple 公证，TeamIdentifier 未设置
6. **Universal Binary**，支持 Intel 和 Apple Silicon
7. **标准 Electron 多进程模型**，有 GPU/Plugin/Renderer Helper 进程

### 11.2 不被风控的核心原因

1. **用户已登录的持久化 session**（最关键因素）
2. **正常用户住宅 IP**（非代理/VPN）
3. **交互式 GUI 操作**（非纯自动化批量操作）
4. **Electron UA 未被 Ozon 拦截**（目前策略）
5. **标准 Electron 应用特征**（与真实用户行为一致）

### 11.3 对我们的启示

1. **登录态比 stealth 更重要**：优先解决 cookie/session 持久化问题
2. **IP 信誉很关键**：避免使用低信誉代理 IP，优先使用住宅 IP
3. **行为模式需模拟用户**：避免高频批量操作，加入随机延迟
4. **Electron 方案可行**：但需要解决登录态问题，stealth 不是关键
5. **不要过度修改 UA**：手动覆盖 UA 可能触发异常检测，保持与 TLS 指纹一致

---

## 12. 建议

### 12.1 短期（解决当前拦截）

1. **复用用户 Chrome session**：通过 `OZON_CHROME_USER_DATA_DIR` 指向用户真实 Chrome profile
2. **验证 IP 是否正常**：在相同网络下用无痕模式访问 Ozon，确认是否被拦截
3. **注入有效 cookie**：从用户浏览器导出 Ozon cookie 并注入到 CDP Chrome

### 12.2 中期（Electron 方案）

1. **实现 session 持久化**：使用 `session.fromPartition('persist:ozon')` 持久化登录态
2. **加载毛子 ERP 插件**：通过 `session.loadExtension()` 加载插件
3. **实现用户登录流程**：在 Electron 窗口中完成 Ozon 登录

### 12.3 长期（完整 Electron 应用）

1. **构建独立 Electron 应用**：参考毛子ERP 的架构
2. **实现完整的采集引擎**：collect/scroll/enrich
3. **实现 Rust-Electron IPC**：JSON-RPC over stdio
4. **实现应用打包分发**：electron-builder

---

## 附录 A：Electron 版本推断

从 Frameworks 结构和依赖版本推断：
- Electron 版本：约 31.x（基于 Chromium 126.0.6478.x）
- Node.js 版本：约 20.x
- V8 版本：约 12.6.x

## 附录 B：与我们的 CDP Chrome 方案对比

| 维度 | 毛子ERP (Electron) | 我们的 CDP Chrome |
|------|-------------------|------------------|
| 框架 | Electron 31.x | Chrome 126 + CDP |
| 会话管理 | `session.fromPartition()` | `--user-data-dir` |
| 插件加载 | 未使用 | `--load-extension` |
| UA 策略 | Electron 默认 UA | 手动覆盖 Chrome UA |
| 反检测 | 无 | 有（但注入可能失败） |
| 登录态 | 持久化 session | 临时 profile |
| 数据采集 | cheerio + executeJavaScript | CDP evaluate + HTTP |
| 本地存储 | sql.js + electron-store | SQLite (Rust) |
| 签名 | adhoc | N/A |
| 分发 | electron-builder | 内部使用 |
