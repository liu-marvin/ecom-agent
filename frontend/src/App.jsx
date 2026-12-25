import { useState, useEffect, createContext, useContext } from 'react';
import { AppShell, PageContainer, EmptyPage } from './components/layout';
import { Breadcrumb } from './components/ui/Breadcrumb';

import Tasks from './views/Tasks';
import Collection from './views/Collection';
import ListingDrafts from './views/ListingDrafts';
import LogisticsConfig from './views/LogisticsConfig';
import Shops from './views/Shops';
import Settings from './views/Settings';
import ProductEditor from './views/ProductEditor';

const NAVIGATION = [
  { key: 'tasks', label: '选品任务', icon: 'layout-dashboard' },
  { key: 'collection', label: '采集箱', icon: 'archive' },
  { key: 'listing-drafts', label: '上架草稿', icon: 'file-text' },
  { key: 'logistics', label: '物流配置', icon: 'truck' },
  { key: 'shops', label: '店铺配置', icon: 'store' },
  { key: 'settings', label: '系统配置', icon: 'settings' },
];

const NavigationContext = createContext(null);

export function useNavigation() {
  const context = useContext(NavigationContext);
  if (!context) {
    throw new Error('useNavigation must be used within NavigationProvider');
  }
  return context;
}

export function NavigationProvider({ children }) {
  const [currentView, setCurrentView] = useState('tasks');
  const [viewParams, setViewParams] = useState(null);

  const navigate = (key, params = null) => {
    setCurrentView(key);
    setViewParams(params);
  };

  return (
    <NavigationContext.Provider value={{ currentKey: currentView, currentParams: viewParams, navigate }}>
      {children}
    </NavigationContext.Provider>
  );
}

function AppContent() {
  const { currentKey, currentParams, navigate } = useNavigation();
  const current = NAVIGATION.find((n) => n.key === currentKey);

  const renderView = () => {
    switch (currentKey) {
      case 'tasks':
        return <Tasks onNavigate={navigate} />;
      case 'collection':
        return (
          <Collection
            onEdit={(productId) => navigate('product-editor', { productId, from: 'collection' })}
            onOpenDrafts={() => navigate('listing-drafts')}
          />
        );
      case 'listing-drafts':
        return (
          <ListingDrafts
            onBack={() => navigate('collection')}
            onEditDraft={({ productId, draftId, shopId }) =>
              navigate('product-editor', { productId, draftId, shopId, from: 'listing-drafts' })
            }
          />
        );
      case 'logistics':
        return <LogisticsConfig />;
      case 'shops':
        return <Shops />;
      case 'settings':
        return <Settings />;
      case 'product-editor':
        return (
          <ProductEditor
            productId={currentParams?.productId}
            draftId={currentParams?.draftId ?? null}
            shopId={currentParams?.shopId ?? null}
            onBack={() => navigate(currentParams?.from === 'listing-drafts' ? 'listing-drafts' : 'collection')}
          />
        );
      default:
        return (
          <EmptyPage
            icon="alert-circle"
            title="页面未找到"
            description="请从左侧菜单选择一个功能模块"
          />
        );
    }
  };

  if (currentKey === 'product-editor') {
    const parentKey = currentParams?.from === 'listing-drafts' ? 'listing-drafts' : 'collection';
    const parentLabel = parentKey === 'listing-drafts' ? '上架草稿' : '采集箱';
    return (
      <PageContainer
        breadcrumb={
          <Breadcrumb
            items={[
              { label: '首页', icon: 'home', onClick: () => navigate('tasks') },
              { label: parentLabel, onClick: () => navigate(parentKey) },
              { label: '商品编辑与 AI 上架准备' },
            ]}
          />
        }
      >
        {renderView()}
      </PageContainer>
    );
  }

  return (
    <PageContainer
      breadcrumb={
        <Breadcrumb
          items={[
            { label: '首页', icon: 'home', onClick: () => navigate('tasks') },
            { label: current?.label || '工作台', icon: current?.icon },
          ]}
        />
      }
    >
      {renderView()}
    </PageContainer>
  );
}

function AppShellLayout({ theme, setTheme }) {
  const { currentKey, navigate } = useNavigation();
  const [sidebarCollapsed, setSidebarCollapsed] = useState(
    () => localStorage.getItem('sidebar-collapsed') === 'true'
  );

  useEffect(() => {
    localStorage.setItem('sidebar-collapsed', String(sidebarCollapsed));
  }, [sidebarCollapsed]);

  const activeNavKey = currentKey === 'product-editor' ? 'collection' : currentKey;

  return (
    <AppShell
      navigation={NAVIGATION}
      activeKey={activeNavKey}
      onNavigate={navigate}
      sidebarCollapsed={sidebarCollapsed}
      onSidebarCollapseChange={setSidebarCollapsed}
      theme={theme}
      onThemeChange={setTheme}
    >
      <AppContent />
    </AppShell>
  );
}

export default function App() {
  const [theme, setTheme] = useState(() => localStorage.getItem('theme') || 'dark');

  useEffect(() => {
    document.documentElement.setAttribute('data-theme', theme);
    localStorage.setItem('theme', theme);
  }, [theme]);

  return (
    <NavigationProvider>
      <AppShellLayout theme={theme} setTheme={setTheme} />
    </NavigationProvider>
  );
}
