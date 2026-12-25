import React from 'react';
import { createRoot } from 'react-dom/client';
import App from './App.jsx';
// 旧版组件类（.badge/.card/.btn/.panel 等）仍被尚未迁移的页面使用，需保留。
// index.css 提供新的设计令牌与工具类，放在后面以覆盖旧 :root 变量。
import '../styles.css';
import './index.css';

createRoot(document.getElementById('root')).render(<App />);