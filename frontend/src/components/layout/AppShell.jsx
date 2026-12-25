import { useState, useEffect, useRef } from 'react';
import { cn } from '../../lib/utils';
import { Icon } from '../ui/Icon';
import { PageHeader } from '../ui/Breadcrumb';
import { ToastProvider } from '../ui/Toast';

/**
 * 应用外壳 - 主布局组件
 * 包含侧边栏、顶部导航、主内容区
 */
export function AppShell({
  children,
  navigation = [],
  activeKey,
  user,
  onNavigate,
  sidebarCollapsed: controlledCollapsed,
  onSidebarCollapseChange,
  theme: controlledTheme,
  onThemeChange,
  className,
  ...props
}) {
  const [sidebarCollapsed, setSidebarCollapsed] = useState(
    () => localStorage.getItem('sidebar-collapsed') === 'true'
  );
  const [mobileMenuOpen, setMobileMenuOpen] = useState(false);
  const [internalTheme, setInternalTheme] = useState(
    () => localStorage.getItem('theme') || 'dark'
  );
  const sidebarRef = useRef(null);

  const isCollapsed = controlledCollapsed !== undefined ? controlledCollapsed : sidebarCollapsed;
  const theme = controlledTheme !== undefined ? controlledTheme : internalTheme;

  useEffect(() => {
    if (controlledCollapsed === undefined) {
      localStorage.setItem('sidebar-collapsed', String(sidebarCollapsed));
    }
  }, [sidebarCollapsed, controlledCollapsed]);

  useEffect(() => {
    if (controlledTheme === undefined) {
      document.documentElement.setAttribute('data-theme', internalTheme);
      localStorage.setItem('theme', internalTheme);
    }
  }, [internalTheme, controlledTheme]);

  // 键盘快捷键 Cmd/Ctrl + B 切换侧边栏
  useEffect(() => {
    const handleKeyDown = (e) => {
      if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'b') {
        e.preventDefault();
        if (controlledCollapsed !== undefined) {
          onSidebarCollapseChange?.(!isCollapsed);
        } else {
          setSidebarCollapsed((prev) => !prev);
        }
      }
    };
    window.addEventListener('keydown', handleKeyDown);
    return () => window.removeEventListener('keydown', handleKeyDown);
  }, [controlledCollapsed, onSidebarCollapseChange, isCollapsed]);

  const toggleSidebar = () => {
    if (controlledCollapsed !== undefined) {
      onSidebarCollapseChange?.(!isCollapsed);
    } else {
      setSidebarCollapsed((prev) => !prev);
    }
  };

  const toggleTheme = () => {
    const next = theme === 'light' ? 'dark' : 'light';
    if (controlledTheme !== undefined) {
      onThemeChange?.(next);
    } else {
      setInternalTheme(next);
    }
  };

  const resolvedKey = activeKey || (typeof onNavigate === 'object' ? onNavigate?.currentKey : undefined);

  return (
    <ToastProvider>
      <div
        className={cn(
          'app-shell grid grid-cols-1 h-screen overflow-hidden transition-all duration-[var(--duration-normal)] ease-out',
          isCollapsed ? 'lg:grid-cols-[64px_1fr]' : 'lg:grid-cols-[228px_1fr]',
          className
        )}
        {...props}
      >
        {/* 移动端遮罩 */}
        {mobileMenuOpen && (
          <div
            className="fixed inset-0 z-30 bg-black/55 backdrop-blur-[2px] lg:hidden animate-fade-in"
            onClick={() => setMobileMenuOpen(false)}
            aria-hidden="true"
          />
        )}

        {/* 侧边栏 */}
        <Sidebar
          ref={sidebarRef}
          navigation={navigation}
          collapsed={isCollapsed}
          onToggle={toggleSidebar}
          activeKey={resolvedKey}
          onNavigate={(key) => {
            if (typeof onNavigate === 'function') onNavigate(key);
            else onNavigate?.navigate?.(key);
            setMobileMenuOpen(false);
          }}
          mobileMenuOpen={mobileMenuOpen}
          onMobileMenuClose={() => setMobileMenuOpen(false)}
        />

        {/* 主内容区 */}
        <main className="flex flex-col min-w-0 overflow-hidden relative">
          <Header
            title="AI 选品工具"
            onMenuClick={() => setMobileMenuOpen(true)}
            onThemeToggle={toggleTheme}
            theme={theme}
            sidebarCollapsed={isCollapsed}
            onSidebarToggle={toggleSidebar}
            user={user}
          />

          <div className="flex-1 overflow-y-auto overflow-x-hidden p-4 lg:p-6">
            {children}
          </div>
        </main>
      </div>
    </ToastProvider>
  );
}

const Sidebar = ({
  navigation = [],
  collapsed,
  onToggle,
  activeKey,
  onNavigate,
  mobileMenuOpen,
}) => {
  const navItems = navigation.length
    ? navigation
    : [
        { key: 'tasks', label: '选品任务', icon: 'layout-dashboard' },
        { key: 'collection', label: '采集箱', icon: 'archive' },
        { key: 'listing-drafts', label: '上架草稿', icon: 'file-text' },
        { key: 'logistics', label: '物流配置', icon: 'truck' },
        { key: 'shops', label: '店铺配置', icon: 'store' },
        { key: 'settings', label: '系统配置', icon: 'settings' },
      ];

  return (
    <aside
      className={cn(
        'sidebar fixed lg:relative z-40 h-full top-0 left-0',
        'bg-[var(--color-bg-deep)] lg:bg-[var(--surface-solid)] border-r border-[var(--color-border)]',
        'flex flex-col transition-all duration-[var(--duration-normal)] ease-out',
        collapsed ? 'w-16' : 'w-[228px]',
        mobileMenuOpen ? 'translate-x-0' : '-translate-x-full lg:translate-x-0'
      )}
      role="navigation"
      aria-label="主导航"
    >
      {/* Logo 区域 */}
      <div
        className={cn(
          'brand flex items-center gap-3 h-14 lg:h-16 px-4',
          'border-b border-[var(--color-border)] cursor-pointer select-none',
          collapsed && 'justify-center px-2'
        )}
        onClick={onToggle}
        role="button"
        tabIndex={0}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault();
            onToggle();
          }
        }}
        aria-label={collapsed ? '展开侧边栏' : '收缩侧边栏'}
        title={collapsed ? '展开侧边栏 (⌘B)' : '收缩侧边栏 (⌘B)'}
      >
        <div className="flex-shrink-0 w-8 h-8 rounded-[var(--radius-sm)] bg-[var(--color-primary-weak)] border border-[var(--color-primary-strong)] flex items-center justify-center text-[var(--color-primary)]">
          <Icon name="package" size={17} />
        </div>
        {!collapsed && (
          <div className="overflow-hidden min-w-0">
            <div className="text-[14px] font-semibold text-[var(--color-text)] truncate leading-tight">
              AI 选品台
            </div>
            <div className="text-[11px] text-[var(--color-text-muted)] truncate mt-0.5">
              Ozon 跨境本地工作站
            </div>
          </div>
        )}
      </div>

      {/* 导航菜单 */}
      <nav className="flex-1 overflow-y-auto p-2.5 space-y-1" aria-label="功能菜单">
        {navItems.map((item) => {
          const active = activeKey === item.key;
          return (
            <button
              key={item.key}
              type="button"
              className={cn(
                'relative w-full flex items-center gap-2.5 px-3 py-2 rounded-[var(--radius-sm)] cursor-pointer',
                'text-[13px] transition-colors duration-[var(--duration-fast)] ease-out',
                'focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-[var(--color-focus-ring)]',
                active
                  ? 'bg-[var(--color-primary-weak)] text-[var(--color-primary)] font-medium border border-[var(--color-primary-strong)]'
                  : 'text-[var(--color-text-muted)] hover:text-[var(--color-text)] hover:bg-[var(--color-surface-elevated)] border border-transparent',
                collapsed && 'justify-center px-2'
              )}
              onClick={() => onNavigate?.(item.key)}
              title={collapsed ? item.label : undefined}
              aria-label={item.label}
              aria-current={active ? 'page' : undefined}
            >
              <Icon name={item.icon} size={17} className="flex-shrink-0" />
              {!collapsed && <span className="truncate">{item.label}</span>}
            </button>
          );
        })}
      </nav>

      {/* 底部状态 */}
      <div className="p-3 border-t border-[var(--color-border)]">
        {!collapsed ? (
          <div className="flex items-center gap-2 text-[11px] text-[var(--color-text-subtle)]">
            <Icon name="shield-check" size={14} className="text-[var(--color-success)]" />
            <span className="truncate">本地运行 · 数据不上云</span>
          </div>
        ) : (
          <div className="flex justify-center text-[var(--color-success)]" title="本地运行 · 数据不上云">
            <Icon name="shield-check" size={15} />
          </div>
        )}
      </div>
    </aside>
  );
};

const Header = ({
  title,
  onMenuClick,
  onThemeToggle,
  theme,
  sidebarCollapsed,
  onSidebarToggle,
  user,
}) => {
  return (
    <header
      className={cn(
        'sticky top-0 z-20 h-14 lg:h-16 flex-shrink-0',
        'flex items-center gap-4 border-b border-[var(--color-border)]',
        'bg-[var(--color-bg)] px-4 lg:px-6'
      )}
    >
      <div className="flex items-center gap-3 flex-1 min-w-0">
        <button
          type="button"
          onClick={onMenuClick}
          className="p-2 rounded-[var(--radius-sm)] text-[var(--color-text-muted)] hover:text-[var(--color-text)] hover:bg-[var(--color-surface-elevated)] transition-colors lg:hidden cursor-pointer"
          aria-label="打开菜单"
        >
          <Icon name="menu" size={18} />
        </button>

        <button
          type="button"
          onClick={onSidebarToggle}
          className={cn(
            'hidden lg:inline-flex p-1.5 rounded-[var(--radius-sm)] text-[var(--color-text-muted)] hover:text-[var(--color-text)] hover:bg-[var(--color-surface-elevated)] transition-all cursor-pointer',
            sidebarCollapsed && 'rotate-180'
          )}
          aria-label={sidebarCollapsed ? '展开侧边栏' : '收缩侧边栏'}
          title={sidebarCollapsed ? '展开侧边栏 (⌘B)' : '收缩侧边栏 (⌘B)'}
        >
          <Icon name="chevron-left" size={17} />
        </button>

        <h1 className="text-[15px] font-semibold text-[var(--color-text)] truncate m-0">{title}</h1>
      </div>

      <div className="flex items-center gap-2">
        <button
          type="button"
          onClick={onThemeToggle}
          className="p-2 rounded-[var(--radius-sm)] border border-[var(--color-border)] bg-[var(--color-surface)] text-[var(--color-text-muted)] hover:text-[var(--color-text)] hover:bg-[var(--color-surface-elevated)] transition-colors cursor-pointer"
          aria-label={theme === 'light' ? '切换到深色模式' : '切换到浅色模式'}
          title={theme === 'light' ? '切换到深色模式' : '切换到浅色模式'}
        >
          {theme === 'light' ? <Icon name="moon" size={16} /> : <Icon name="sun" size={16} />}
        </button>

        {user && (
          <div className="flex items-center gap-2 px-3 py-1.5 rounded-[var(--radius-sm)] bg-[var(--color-surface)] border border-[var(--color-border)]">
            <Icon name="user" size={15} className="text-[var(--color-primary)]" />
            <span className="hidden sm:block text-xs font-medium text-[var(--color-text)] truncate max-w-[120px]">
              {user.name || '本地工作站'}
            </span>
          </div>
        )}
      </div>
    </header>
  );
};

export function PageContainer({
  title,
  subtitle,
  breadcrumb,
  action,
  backAction,
  children,
  className,
}) {
  return (
    <div className={cn('w-full', className)}>
      {(title || subtitle || breadcrumb || action || backAction) && (
        <PageHeader
          title={title}
          subtitle={subtitle}
          breadcrumb={breadcrumb}
          action={action}
          backAction={backAction}
        />
      )}
      <div>{children}</div>
    </div>
  );
}

export function EmptyPage({ icon = 'inbox', title, description, action, className }) {
  return (
    <div className={cn('flex flex-col items-center justify-center min-h-[360px] px-4 text-center', className)}>
      {icon && (
        <div className="w-16 h-16 rounded-[var(--radius-lg)] bg-[var(--color-surface-elevated)] border border-[var(--color-border)] flex items-center justify-center text-[var(--color-text-muted)] mb-4">
          {typeof icon === 'string' ? <Icon name={icon} size={28} /> : icon}
        </div>
      )}
      <h2 className="text-[var(--text-h3)] font-semibold text-[var(--color-text)] mb-1.5">{title}</h2>
      {description && (
        <p className="text-[var(--text-sm)] text-[var(--color-text-muted)] max-w-md mx-auto mb-5">
          {description}
        </p>
      )}
      {action && <div className="mt-2">{action}</div>}
    </div>
  );
}
