# AI 选品台 · 全息玻璃 V2 视觉优化方案

> 基于 `ui-ux-pro-max` 设计智能与前期极光毛玻璃方案进行整合升级，深度融合"方案 B · 全息玻璃"设计语言，并补齐圆润组件、明暗模式、水滴 Logo 三大方向。
> **核心约束：所有电商功能、业务逻辑、API 调用、状态流转保持原样，仅进行视觉与交互体验层升级。**

---

## 一、设计方向升级说明

### 1.1 与前期极光方案的继承关系
- **保留**：极光色系（青/紫/粉）、去点线化、高级感定位、商品编辑/图片预览/评价三大功能模块
- **升级**：从"极光毛玻璃"进一步转向"全息玻璃"，强调更强的透明叠加、折射光效、空间纵深
- **新增**：完整亮色模式、全局圆润设计语言、水滴主题 Logo 系统

### 1.2 全息玻璃核心特征
| 特征 | 设计表现 | 技术关键词 |
|------|----------|------------|
| 强透明叠加 | 多层玻璃卡片叠加，下层内容隐约可见 | `backdrop-filter: blur(32px)` |
| 折射光效 | 彩色渐变边框、内发光、边缘高光 | `border-image: linear-gradient(...)` |
| 空间层次 | 背景光晕 → 玻璃面板 → 浮层组件的三层深度 | z-index + blur 强度递进 |
| 未来科技感 | 柔和的光晕、流动的色彩、无硬边 | 圆角、渐变、模糊 |

---

## 二、色彩系统：明暗双模式

### 2.1 暗色模式（Dark）

| Token | 色值 | 用途 |
|-------|------|------|
| `--bg-deep` | `#020205` | 最深背景 |
| `--bg-base` | `#080714` | 页面主背景 |
| `--bg-elevated` | `#0F0F1E` |  elevated 实色面板 |
| `--surface` | `rgba(255,255,255,0.05)` | 全息玻璃基础 |
| `--surface-2` | `rgba(255,255,255,0.09)` | 玻璃 hover/激活 |
| `--primary` | `#00F0FF` | 全息青 |
| `--secondary` | `#B76DFE` | 全息紫 |
| `--accent` | `#FF6BB5` | 全息粉 |
| `--success` | `#00F5C4` | 成功 |
| `--warning` | `#FFD166` | 警告 |
| `--danger` | `#FF6B7A` | 危险 |
| `--text` | `#F5F7FA` | 主文字 |
| `--text-2` | `#9AA3B2` | 次级文字 |
| `--text-3` | `#5C6575` | 辅助文字 |
| `--border` | `rgba(255,255,255,0.10)` | 玻璃边框 |
| `--border-strong` | `rgba(0,240,255,0.40)` | 聚焦/激活边框 |

### 2.2 亮色模式（Light）

| Token | 色值 | 用途 |
|-------|------|------|
| `--bg-deep` | `#EEF1F7` | 最深背景 |
| `--bg-base` | `#F5F7FB` | 页面主背景 |
| `--bg-elevated` | `#FFFFFF` | elevated 实色面板 |
| `--surface` | `rgba(255,255,255,0.72)` | 全息玻璃基础 |
| `--surface-2` | `rgba(255,255,255,0.90)` | 玻璃 hover/激活 |
| `--primary` | `#00A8B5` | 全息青（降低亮度） |
| `--secondary` | `#8B5CF6` | 全息紫 |
| `--accent` | `#E85D9A` | 全息粉 |
| `--success` | `#10B981` | 成功 |
| `--warning` | `#F59E0B` | 警告 |
| `--danger` | `#EF4444` | 危险 |
| `--text` | `#0F172A` | 主文字 |
| `--text-2` | `#475569` | 次级文字 |
| `--text-3` | `#94A3B8` | 辅助文字 |
| `--border` | `rgba(15,23,42,0.08)` | 玻璃边框 |
| `--border-strong` | `rgba(0,168,181,0.45)` | 聚焦/激活边框 |

### 2.3 模式切换规则
- 通过 `data-theme="dark"` / `data-theme="light"` 属性在 `<html>` 或 `<body>` 上切换
- 所有颜色使用 CSS 变量，切换时整体过渡 `transition: background-color 300ms ease, color 300ms ease`
- 玻璃效果在亮色模式下使用更高不透明度（72% vs 5%），确保内容可读性
- 背景光晕在亮色模式下使用更柔和的淡彩色

---

## 三、全息玻璃应用规范

### 3.1 玻璃层级（四层深度）

| 层级 | blur | 不透明度 | 边框 | 用途 |
|------|------|----------|------|------|
| Holographic-1 | 16px | 5% / 60% | 1px rgba 10% | 标签、小按钮 |
| Holographic-2 | 28px | 8% / 75% | 1px rgba 12% | 卡片、列表项 |
| Holographic-3 | 40px | 10% / 85% | 1px rgba 14% | 侧边栏、顶部导航 |
| Holographic-4 | 56px | 12% / 92% | 1.5px gradient | 模态框、抽屉、全屏覆盖 |

### 3.2 折射光效
```css
.holo-border {
  border: 1px solid transparent;
  background: linear-gradient(var(--surface), var(--surface)) padding-box,
              linear-gradient(135deg, rgba(0,240,255,0.4), rgba(183,109,254,0.3), rgba(255,107,181,0.25)) border-box;
}
```

### 3.3 顶部高光与内发光
```css
.holo-panel {
  background: var(--surface);
  backdrop-filter: blur(32px) saturate(180%);
  border: 1px solid var(--border);
  box-shadow:
    0 20px 60px rgba(0,0,0,0.25),
    inset 0 1px 0 rgba(255,255,255,0.16);
}
```

### 3.4 空间层次构建
1. **底层**：深色/浅色背景 + 环境光晕 blob
2. **中层**：玻璃卡片与面板，透过可见底层光晕
3. **上层**：按钮、徽章、输入框等交互组件，带有更强的不透明度或实色背景

---

## 四、圆润设计语言规范

### 4.1 圆角系统

| 元素 | 圆角值 | 说明 |
|------|--------|------|
| 卡片 | 24px | 大圆角，柔和高级感 |
| 大按钮 | 16px | 饱满圆润 |
| 中按钮 | 14px | 标准按钮 |
| Pill 按钮/标签 | 999px | 胶囊形 |
| 输入框 | 14px | 与按钮协调 |
| 图标容器 | 12px | 统一方形圆角 |
| 小标签 | 10px | 微圆角 |
| 头像 | 50% | 圆形 |

### 4.2 图标系统圆润化
- **线条端点**：全部使用 `stroke-linecap="round"`
- **拐角**：全部使用 `stroke-linejoin="round"`
- **容器**：统一 12px 圆角方形玻璃背景
- **尺寸**：24×24 viewBox，2px 描边，视觉重量一致
- **风格**：简洁线性图标，无尖锐棱角

### 4.3 按钮圆润化
```css
.btn {
  border-radius: 16px;
  padding: 12px 22px;
  font-weight: 600;
  transition: all 200ms cubic-bezier(0.16,1,0.3,1);
}
.btn-pill { border-radius: 999px; }
.btn-icon { border-radius: 14px; width: 40px; height: 40px; }
```

### 4.4 可读性保障
- 玻璃上的按钮/图标必须保证与背景的对比度
- 重要操作按钮优先使用 `solid` 或高不透明度背景
- 图标在玻璃背景上使用 `drop-shadow` 增强识别

---

## 五、Logo 系统调整：水滴主题

### 5.1 方案 A：Aurora Cube · 极光立方（备选保留）
- 保持原极简几何立方方案
- 更新圆角至 14px，使其更柔和
- 提供暗色/亮色两种单色版本

### 5.2 方案 B（新）：Droplet Orbit · 水滴轨道
- **图形**：一个饱满圆润的水滴形状，内部有一条弧线环绕光点
- **寓意**：水滴 = 清晰/纯净/流动性，轨道 = AI 循环优化/全球化
- **色彩**：水滴主体使用全息渐变（青→紫→粉），暗色模式可单色白，亮色模式可单色深灰
- **适配**：提供实心版、描边版、单色版

### 5.3 方案 C（新）：Droplet Prism · 水滴棱镜
- **图形**：水滴外形内嵌一个三角形棱镜，折射出三道光谱
- **寓意**：水滴 = 选品洞察的聚焦，棱镜 = AI 将数据分解为可执行策略
- **色彩**：水滴轮廓全息渐变，内部棱镜使用青/紫/粉三色光谱
- **适配**：暗色模式强调发光感，亮色模式强调折射感

### 5.4 Logo 使用规范
| 场景 | 尺寸 | 版本 | 模式 |
|------|------|------|------|
| 导航栏 | 32px | 简化图标 | 暗色/亮色单色 |
| Hero 区域 | 100px | 完整彩色渐变 | 自动适配 |
| favicon | 32/180px | 图标 | 单色 |
| 加载动画 | 40px | 图标 | 呼吸光效 |
| 打印 | 矢量 | 单色 | 深/浅各一版 |

---

## 六、明暗模式切换组件

### 6.1 切换按钮设计
- 位置：顶部导航栏右侧
- 样式：玻璃胶囊按钮，内含太阳/月亮图标
- 交互：点击后平滑切换 `data-theme`，图标旋转 180°
- 状态记忆：使用 `localStorage` 保存用户选择

### 6.2 切换动画
```css
:root, [data-theme="dark"] {
  --bg-base: #080714;
  --text: #F5F7FA;
  /* ... */
}
[data-theme="light"] {
  --bg-base: #F5F7FB;
  --text: #0F172A;
  /* ... */
}
* {
  transition: background-color 250ms ease, color 250ms ease, border-color 250ms ease, box-shadow 250ms ease;
}
```

### 6.3 系统偏好自动适配
```js
const prefersDark = window.matchMedia('(prefers-color-scheme: dark)').matches;
const saved = localStorage.getItem('theme');
document.documentElement.setAttribute('data-theme', saved || (prefersDark ? 'dark' : 'light'));
```

---

## 七、组件设计规范 V2

### 7.1 全息玻璃卡片
```css
.card-holo {
  background: var(--surface);
  backdrop-filter: blur(32px) saturate(180%);
  -webkit-backdrop-filter: blur(32px) saturate(180%);
  border: 1px solid var(--border);
  border-radius: 24px;
  box-shadow:
    0 20px 60px rgba(0,0,0,0.2),
    inset 0 1px 0 rgba(255,255,255,0.14);
  transition: all 250ms var(--easing);
}
.card-holo:hover {
  transform: translateY(-3px);
  border-color: rgba(0,240,255,0.25);
  box-shadow: 0 28px 80px rgba(0,0,0,0.3);
}
```

### 7.2 圆润按钮
```css
.btn-primary {
  background: linear-gradient(135deg, #00F0FF 0%, #00D4E0 100%);
  color: #020205;
  border-radius: 16px;
  padding: 12px 22px;
  font-weight: 600;
  box-shadow: 0 6px 24px rgba(0,240,255,0.25);
}
.btn-primary:hover { transform: translateY(-2px); box-shadow: 0 10px 32px rgba(0,240,255,0.4); }
.btn-primary:active { transform: scale(0.97); }
```

### 7.3 圆润图标按钮
```css
.icon-btn {
  width: 40px;
  height: 40px;
  border-radius: 14px;
  background: var(--surface);
  border: 1px solid var(--border);
  display: flex;
  align-items: center;
  justify-content: center;
  color: var(--text-2);
  transition: all 200ms ease;
}
.icon-btn:hover { background: var(--surface-2); color: var(--text); border-color: var(--border-strong); }
```

### 7.4 输入框
```css
.input-holo {
  background: var(--surface);
  border: 1px solid var(--border);
  border-radius: 14px;
  padding: 12px 16px;
  color: var(--text);
  transition: all 200ms ease;
}
.input-holo:focus {
  border-color: var(--border-strong);
  box-shadow: 0 0 0 4px rgba(0,240,255,0.12);
}
```

### 7.5 表格
- 表头：全息玻璃 + 大写标签 + 全息渐变下划线
- 行 hover：整行背景变亮 + 操作图标按钮渐显
- 选中行：左侧 4px 圆角全息渐变竖条

---

## 八、关键页面调整说明

### 8.1 商品编辑页
- 卡片圆角统一 24px，内部输入框 14px
- 按钮统一 16px 圆角，保存/取消按钮饱满圆润
- 右侧辅助轨使用更强玻璃 blur(40px)
- 图片缩略图圆角 16px，hover 时全息边框发光

### 8.2 图片放大预览
- Lightbox 模态框使用 Holographic-4 最强玻璃效果
- 导航按钮改为圆润图标按钮（14px 圆角）
- 缩放控制按钮使用 pill 胶囊形

### 8.3 用户评价系统
- 评价卡片 24px 圆角
- 头像 50% 圆形
- 评分星星使用圆润五角星（stroke-linejoin round）
- 标签使用 999px pill 形

---

## 九、技术实现建议

### 9.1 CSS 架构
```css
:root {
  /* 默认暗色变量 */
  --bg-base: #080714;
  --text: #F5F7FA;
  /* ... */
}
[data-theme="light"] {
  --bg-base: #F5F7FB;
  --text: #0F172A;
  /* ... */
}
```

### 9.2 主题切换组件（React）
```jsx
const [theme, setTheme] = useState(localStorage.getItem('theme') || 'dark');
useEffect(() => {
  document.documentElement.setAttribute('data-theme', theme);
  localStorage.setItem('theme', theme);
}, [theme]);
```

### 9.3 玻璃效果性能
- 仅对必要元素使用 `backdrop-filter`
- 避免大面积玻璃叠加（最多 2-3 层）
- 动画仅使用 transform/opacity
- 亮色模式下降低 blur 强度以提升性能

### 9.4 图标实现
- 所有图标统一为内联 SVG 组件
- 使用 `stroke-linecap="round"` 和 `stroke-linejoin="round"`
- 图标容器统一 12px 圆角
- 支持 `currentColor` 以便跟随主题色

---

## 十、交付物清单

| 交付物 | 说明 |
|--------|------|
| `holographic-glass-redesign-v2.md` | 本设计修改方案文档 |
| `holographic-glass-showcase.html` | 交互式展示：全息玻璃效果、圆润组件、明暗切换、水滴 Logo |

---

## 十一、待确认事项

1. **全息玻璃强度**：当前使用 `blur(32px)` + 强透明叠加，是否需要更强或更克制的玻璃效果？
2. **水滴 Logo 方向**：倾向 B（水滴轨道）还是 C（水滴棱镜）？或希望进一步融合两者？
3. **亮色模式偏好**：当前亮色模式为柔和浅灰白底，是否需要更纯白的背景？
4. **圆角大小**：卡片 24px / 按钮 16px / 图标容器 12px 是否符合预期？
5. **是否进入编码实现**：确认后开始对 `frontend/` 进行实际代码改造
