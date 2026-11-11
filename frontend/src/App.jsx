import { useState, useEffect } from 'react';
import { ToastProvider } from './ui.jsx';
import Icon from './components/Icon.jsx';
import Tasks from './views/Tasks.jsx';
import Collection from './views/Collection.jsx';
import Shops from './views/Shops.jsx';
import Settings from './views/Settings.jsx';
import LogisticsConfig from './views/LogisticsConfig.jsx';
import ProductEditor from './views/ProductEditor.jsx';
import ListingDrafts from './views/ListingDrafts.jsx';

const NAV = [
  { key: 'tasks', label: '选品任务', icon: 'tasks' },
  { key: 'collection', label: '采集箱', icon: 'collection' },
  { key: 'listing-drafts', label: '上架草稿', icon: 'listingDrafts' },
  { key: 'logistics', label: '物流配置', icon: 'logistics' },
  { key: 'shops', label: '店铺配置', icon: 'shops' },
  { key: 'settings', label: '系统配置', icon: 'settings' },
];

export default function App() {
  const [view, setView] = useState('tasks');
  const [viewParams, setViewParams] = useState(null);
  const [theme, setTheme] = useState(localStorage.getItem('theme') || 'dark');
  // 侧边栏收缩状态：从 localStorage 持久化
  const [sidebarCollapsed, setSidebarCollapsed] = useState(
    () => localStorage.getItem('sidebar-collapsed') === 'true'
  );
  // 移动端侧边栏展开状态
  const [mobileMenuOpen, setMobileMenuOpen] = useState(false);

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    localStorage.setItem('theme', theme);
  }, [theme]);

  // 持久化侧边栏收缩状态
  useEffect(() => {
    localStorage.setItem('sidebar-collapsed', String(sidebarCollapsed));
  }, [sidebarCollapsed]);

  const navigate = (key, params = null) => {
    setView(key);
    setViewParams(params);
    setMobileMenuOpen(false);
  };

  const current = NAV.find((n) => n.key === view);

  return (
    <ToastProvider>
      <div className={`app ${sidebarCollapsed ? 'sidebar-collapsed' : ''} ${mobileMenuOpen ? 'mobile-menu-open' : ''}`}>
        {/* 移动端遮罩 */}
        <div className="mobile-overlay" onClick={() => setMobileMenuOpen(false)} />

        <aside className="sidebar">
          {/* 点击 logo 区域切换侧边栏展开/收缩 */}
          <div
            className="brand"
            onClick={() => setSidebarCollapsed(!sidebarCollapsed)}
            style={{ cursor: 'pointer' }}
            title={sidebarCollapsed ? '展开侧边栏' : '收缩侧边栏'}
          >
            <div className="logo">
              <svg width="20" height="20" viewBox="0 0 88 88" fill="none" style={{ overflow: 'visible' }}>
                <defs>
                  <radialGradient id="app-logo-orb" cx="30%" cy="25%" r="80%">
                    <stop offset="0%" stopColor="rgba(255,255,255,0.85)" />
                    <stop offset="35%" stopColor="var(--primary, #00F0FF)" />
                    <stop offset="70%" stopColor="var(--secondary, #A78BFA)" />
                    <stop offset="100%" stopColor="var(--accent, #FF7AC6)" />
                  </radialGradient>
                  <filter id="app-logo-glow" x="-50%" y="-50%" width="200%" height="200%">
                    <feDropShadow dx="0" dy="0" stdDeviation="3" floodColor="var(--primary, #00F0FF)" floodOpacity="0.6" />
                  </filter>
                </defs>
                <circle cx="44" cy="44" r="34" fill="url(#app-logo-orb)" fillOpacity="0.22" stroke="rgba(255,255,255,0.35)" strokeWidth="2" filter="url(#app-logo-glow)" />
                <circle cx="44" cy="34" r="5" fill="var(--primary, #00F0FF)" />
                <circle cx="32" cy="48" r="4" fill="var(--accent, #FF7AC6)" />
                <circle cx="56" cy="48" r="4" fill="var(--secondary, #A78BFA)" />
              </svg>
            </div>
            <div className="brand-text">
              <div className="name">AI 选品</div>
              <div className="sub">Ozon 跨境选品台</div>
            </div>
          </div>
          {NAV.map((n) => (
            <button
              key={n.key}
              className={`nav-item ${view === n.key ? 'active' : ''}`}
              onClick={() => navigate(n.key)}
              title={sidebarCollapsed ? n.label : undefined}
            >
              <span className="ico">
                <Icon name={n.icon} size={18} />
              </span>
              <span className="nav-label">{n.label}</span>
            </button>
          ))}
          <div className="spacer" />
          <div className="side-foot">
            <span className="foot-text">本地运行 · 数据不上云</span>
          </div>
        </aside>

        <main className="main">
          <div className="topbar">
            <div className="topbar-left">
              {/* 移动端汉堡菜单 */}
              <button
                className="icon-btn mobile-menu-btn"
                onClick={() => setMobileMenuOpen(!mobileMenuOpen)}
                aria-label="菜单"
                title="菜单"
              >
                <Icon name="menu" size={18} />
              </button>
              {/* 桌面端收缩按钮 */}
              <h1>{current?.label}</h1>
            </div>
            <div className="right">
              <button
                className="theme-toggle"
                onClick={() => setTheme(theme === 'light' ? 'dark' : 'light')}
                aria-label={theme === 'light' ? '切换到暗色' : '切换到亮色'}
                title={theme === 'light' ? '切换到暗色' : '切换到亮色'}
              >
                <svg className="icon-sun" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                  <circle cx="12" cy="12" r="5" />
                  <path d="M12 1v2M12 21v2M4.22 4.22l1.42 1.42M18.36 18.36l1.42 1.42M1 12h2M21 12h2M4.22 19.78l1.42-1.42M18.36 5.64l1.42-1.42" />
                </svg>
                <svg className="icon-moon" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                  <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z" />
                </svg>
              </button>
            </div>
          </div>
          <div className="content">
            {view === 'tasks' && <Tasks />}
            {view === 'collection' && (
              <Collection
                onEdit={(productId) => navigate('product-editor', { productId })}
                onOpenDrafts={() => navigate('listing-drafts')}
              />
            )}
            {view === 'listing-drafts' && (
              <ListingDrafts
                onBack={() => navigate('collection')}
                onEditDraft={({ productId, draftId, shopId }) =>
                  navigate('product-editor', { productId, draftId, shopId })
                }
              />
            )}
            {view === 'logistics' && <LogisticsConfig />}
            {view === 'shops' && <Shops />}
            {view === 'settings' && <Settings />}
            {view === 'product-editor' && (
              <ProductEditor
                productId={viewParams?.productId}
                draftId={viewParams?.draftId ?? null}
                shopId={viewParams?.shopId ?? null}
                onBack={() => navigate('collection')}
              />
            )}
          </div>
        </main>
      </div>
    </ToastProvider>
  );
}
