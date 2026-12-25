import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

// 开发态：Vite 跑在 5173，/api 代理到 Rust 后端 127.0.0.1:8000。
// 生产态：npm run build 产出 dist/，由 Rust 后端（axum）直接托管，同源调用 /api。
export default defineConfig({
  plugins: [react(), tailwindcss()],
  server: {
    port: 5173,
    proxy: {
      '/api': 'http://127.0.0.1:8000',
    },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    rollupOptions: {
      // 注意：Tauri 的 JS API 包（@tauri-apps/api 及各 plugin）必须被打包进生产 bundle，
      // 不能标记为 external。openExternal 通过动态 import('@tauri-apps/plugin-opener') 调用，
      // 若 external 则生产/移动端构建中该模块不会被打包，运行时解析裸模块名会抛错，
      // 最终回退到 window.open（在 Tauri 移动端 webview 内为 no-op，导致“打开”无反应）。
      // 这些包本身已是纯 ESM，Vite/Rollup 可正常打包，无需 external。
      external: [],
    },
  },
});