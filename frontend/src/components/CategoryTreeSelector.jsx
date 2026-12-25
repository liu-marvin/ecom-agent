import { useState, useEffect, useCallback, useRef } from 'react';
import { createPortal } from 'react-dom';
import { api } from '../api.js';
import Icon from './Icon.jsx';
import './CategoryTreeSelector.css';

/**
 * 类目树手动选择器（Modal）。
 *
 * 读统一类目目录 `ozon_category_catalog`（`GET /api/ozon/catalog/tree`）。
 * Seller API 同步与 Cookie 同步写同一张表，本组件无需区分数据源。
 *
 * Props：
 * - visible: 是否显示（由外部控制）
 * - onClose: 关闭回调
 * - onSelect: 选中回调 ({ categoryId, categoryName, typeId, typeName, typeIds })
 * - currentCategoryId: 当前已选 categoryId（高亮）
 * - currentTypeId: 当前已选 typeId（高亮）
 */
export default function CategoryTreeSelector({
  visible,
  onClose,
  onSelect,
  currentCategoryId = 0,
  currentTypeId = 0,
}) {
  const [language, setLanguage] = useState('zh'); // 'zh' | 'ru'
  // 已加载的子节点映射：key=父节点 description_category_id，value=节点数组
  const [childrenMap, setChildrenMap] = useState({});
  // 已展开的节点集合：key=description_category_id → true
  const [expanded, setExpanded] = useState({});
  // 正在加载子节点的父 id 集合：key=parentId → true
  const [loadingIds, setLoadingIds] = useState({});
  // 顶层加载错误
  const [rootError, setRootError] = useState(null);
  // 搜索框输入值
  const [searchText, setSearchText] = useState('');
  // 搜索结果（扁平列表）；null 表示未处于搜索态
  const [searchResults, setSearchResults] = useState(null);
  const [searchLoading, setSearchLoading] = useState(false);
  const [searchError, setSearchError] = useState(null);
  // 待确认选中项（点击叶子节点写入，确认时回传）
  const [selected, setSelected] = useState(null);
  // ref 同步镜像：React state 异步更新可能在「点叶子后立即点确认」时丢失，
  // 用 ref 兜底保证确认一定能拿到最后点击的节点。
  const selectedRef = useRef(null);

  /** 打开时重置选中态，避免复用上次的选择。 */
  useEffect(() => {
    if (visible) {
      setSelected(null);
      selectedRef.current = null;
    }
  }, [visible]);

  /** 加载某父节点下的直接子节点（懒加载）。 */
  const loadChildren = useCallback(
    async (parentId) => {
      setLoadingIds((m) => ({ ...m, [parentId]: true }));
      try {
        const res = await api.getCatalogTree({ language, parent_id: parentId, limit: 200 });
        if (res?.ok && Array.isArray(res.nodes)) {
          setChildrenMap((m) => ({ ...m, [parentId]: res.nodes }));
          if (parentId === 0) setRootError(null);
        } else {
          setChildrenMap((m) => ({ ...m, [parentId]: [] }));
          if (parentId === 0) setRootError(res?.error || '加载失败');
        }
      } catch (e) {
        setChildrenMap((m) => ({ ...m, [parentId]: [] }));
        if (parentId === 0) setRootError(e?.message || '加载失败');
      } finally {
        setLoadingIds((m) => {
          const n = { ...m };
          delete n[parentId];
          return n;
        });
      }
    },
    [language]
  );

  /** 打开弹窗或切换语言时：重置状态并重新加载顶层节点。 */
  useEffect(() => {
    if (!visible) return;
    setSearchText('');
    setSearchResults(null);
    setSearchError(null);
    setExpanded({});
    setSelected(null);
    setRootError(null);
    loadChildren(0);
  }, [visible, language]);

  /** 搜索输入 debounce 300ms。 */
  useEffect(() => {
    if (!visible) return;
    const t = setTimeout(async () => {
      const q = searchText.trim();
      if (!q) {
        setSearchResults(null);
        setSearchError(null);
        return;
      }
      setSearchLoading(true);
      setSearchError(null);
      try {
        const res = await api.getCatalogTree({ language, search: q, limit: 50 });
        if (res?.ok && Array.isArray(res.nodes)) {
          setSearchResults(res.nodes);
        } else {
          setSearchResults([]);
          setSearchError(res?.error || '搜索失败');
        }
      } catch (e) {
        setSearchResults([]);
        setSearchError(e?.message || '搜索失败');
      } finally {
        setSearchLoading(false);
      }
    }, 300);
    return () => clearTimeout(t);
  }, [searchText, language, visible]);

  /** 展开/折叠节点（仅当存在子节点时有效）。 */
  const toggleExpand = (node) => {
    const id = Number(node.description_category_id);
    if (!(node.has_children || node.children_count > 0)) return;
    setExpanded((m) => {
      const next = { ...m };
      if (next[id]) delete next[id];
      else next[id] = true;
      return next;
    });
    // 未加载过则懒加载子节点
    if (!expanded[id] && !childrenMap[id]) {
      loadChildren(id);
    }
  };

  /** 点击节点：叶子（type_id>0）选中，中间节点仅展开。 */
  const pick = (node) => {
    if (!(node.type_id > 0)) {
      toggleExpand(node);
      return;
    }
    // state + ref 双写：ref 保证「点叶子后立即点确认」时也能拿到选中项。
    setSelected(node);
    selectedRef.current = node;
  };

  /** 确认选择：回传选中项并关闭。 */
  const handleConfirm = () => {
    // 优先 state，回退 ref（防 state 异步丢失）。
    const chosen = selected || selectedRef.current;
    if (!chosen) {
      console.warn('[CategoryTreeSelector] 确认时未选中任何叶子节点，未回传');
      return;
    }
    const payload = {
      categoryId: Number(chosen.description_category_id) || 0,
      categoryName: displayName(chosen),
      typeId: Number(chosen.type_id) || 0,
      typeName: displayName(chosen),
      typeIds: Array.isArray(chosen.type_ids) ? chosen.type_ids.map(Number) : [],
    };
    onSelect(payload);
    onClose();
  };

  /** 显示名：优先使用后端按语言算好的 display_name，回退自行计算。 */
  const displayName = (node) =>
    node.display_name ||
    (language === 'zh'
      ? node.category_name_zh || node.category_name
      : node.category_name || node.category_name_zh) ||
    '未命名';

  /** 选中路径展示文案（底部栏）。 */
  const selectedPathLabel = selected
    ? `${selected.display_path || selected.path_zh || selected.path_ru || ''}${
        selected.display_path || selected.path_zh || selected.path_ru ? ' > ' : ''
      }${displayName(selected)}（type_id: ${Number(selected.type_id) || 0}）`
    : '';

  /** 渲染树节点（递归）。 */
  const renderNodes = (parentId, level) => {
    if (loadingIds[parentId]) {
      return (
        <div className="cts-node cts-node--loading" style={{ paddingLeft: level * 22 + 12 }}>
          <span className="cts-spinner" />
          <span>加载子分类…</span>
        </div>
      );
    }
    const nodes = childrenMap[parentId] || [];
    if (nodes.length === 0) {
      return (
        <div className="cts-node cts-node--empty" style={{ paddingLeft: level * 22 + 12 }}>
          该节点暂无子分类
        </div>
      );
    }
    return nodes.map((node) => {
      const id = Number(node.description_category_id);
      const tid = Number(node.type_id) || 0;
      const isExpanded = Boolean(expanded[id]);
      const isSelectable = tid > 0;
      const hasKids = node.has_children || node.children_count > 0;
      // 复合主键 (cid, type_id)：同一 cid 的不同 type_id 是不同行，key 必须带上 tid。
      const rowKey = `${id}-${tid}`;
      const isSelected =
        selected &&
        Number(selected.description_category_id) === id &&
        Number(selected.type_id) === tid;
      const isCurrent =
        (id === Number(currentCategoryId) && tid === Number(currentTypeId)) ||
        (tid > 0 && tid === Number(currentTypeId));
      return (
        <div key={rowKey}>
          <div
            className={[
              'cts-node',
              isSelected ? 'is-selected' : '',
              isCurrent ? 'is-current' : '',
              isSelectable ? 'is-selectable' : '',
            ]
              .filter(Boolean)
              .join(' ')}
            style={{ paddingLeft: level * 22 + 12 }}
            onClick={() => (isSelectable ? pick(node) : toggleExpand(node))}
            title={isSelectable ? '点击选择该分类' : '点击展开子分类'}
          >
            <span
              className={`cts-arrow ${hasKids ? '' : 'is-hidden'}`}
              onClick={(e) => {
                e.stopPropagation();
                if (hasKids) toggleExpand(node);
              }}
            >
              {hasKids ? (
                <Icon name={isExpanded ? 'chevronDown' : 'chevronRight'} size={14} />
              ) : null}
            </span>
            <span className="cts-node-name">{displayName(node)}</span>
            {tid > 0 && <span className="cts-count">type {tid}</span>}
            {node.children_count > 0 && (
              <span className="cts-count">{node.children_count}</span>
            )}
          </div>
          {isExpanded && hasKids && renderNodes(id, level + 1)}
        </div>
      );
    });
  };

  /** 渲染树模式主体。 */
  const renderTree = () => {
    if (loadingIds[0]) {
      return (
        <div className="cts-state">
          <span className="cts-spinner" />
          <span>加载中…</span>
        </div>
      );
    }
    if (rootError) {
      return (
        <div className="cts-state cts-state--err">
          <span>加载失败，请重试</span>
          <button type="button" className="btn xs" onClick={() => loadChildren(0)}>
            重试
          </button>
        </div>
      );
    }
    const top = childrenMap[0] || [];
    if (top.length === 0) {
      return <div className="cts-state">暂无分类数据</div>;
    }
    return <div className="cts-tree">{renderNodes(0, 0)}</div>;
  };

  /** 渲染搜索模式主体（扁平列表，每项带完整路径）。 */
  const renderSearch = () => {
    if (searchLoading) {
      return (
        <div className="cts-state">
          <span className="cts-spinner" />
          <span>搜索中…</span>
        </div>
      );
    }
    if (searchError) {
      return (
        <div className="cts-state cts-state--err">
          <span>加载失败，请重试</span>
          <button
            type="button"
            className="btn xs"
            onClick={() => setSearchText(searchText)}
          >
            重试
          </button>
        </div>
      );
    }
    const results = searchResults || [];
    if (results.length === 0) {
      return <div className="cts-state">未找到匹配的分类</div>;
    }
    return (
      <div className="cts-search-list">
        {results.map((node) => {
          const id = Number(node.description_category_id);
          const tid = Number(node.type_id) || 0;
          const isSelectable = tid > 0;
          const isSelected =
            selected &&
            Number(selected.description_category_id) === id &&
            Number(selected.type_id) === tid;
          return (
            <div
              key={`${id}-${tid}`}
              className={[
                'cts-search-item',
                isSelected ? 'is-selected' : '',
                isSelectable ? 'is-selectable' : '',
              ]
                .filter(Boolean)
                .join(' ')}
              onClick={() => (isSelectable ? pick(node) : undefined)}
              title={node.display_path || node.path_zh || node.path_ru || ''}
            >
              <span className="cts-search-path">
                {node.display_path || node.path_zh || node.path_ru || '—'}
              </span>
              <span className="cts-search-name">{displayName(node)}</span>
              {tid > 0 && <span className="cts-count">type {tid}</span>}
            </div>
          );
        })}
      </div>
    );
  };

  if (!visible) return null;

  return createPortal(
    <div className="cts-overlay" onClick={(e) => e.target === e.currentTarget && onClose()}>
      <div className="cts-modal" role="dialog" aria-modal="true">
        <header className="cts-head">
          <h3>选择商品分类</h3>
          <button type="button" className="cts-close" onClick={onClose} aria-label="关闭">
            <Icon name="x" size={18} />
          </button>
        </header>

        <div className="cts-toolbar">
          <div className="cts-search">
            <Icon name="search" size={16} />
            <input
              type="text"
              value={searchText}
              onChange={(e) => setSearchText(e.target.value)}
              placeholder="搜索分类..."
            />
          </div>
          <div className="cts-lang">
            <button
              type="button"
              className={language === 'zh' ? 'active' : ''}
              onClick={() => setLanguage('zh')}
            >
              中文
            </button>
            <button
              type="button"
              className={language === 'ru' ? 'active' : ''}
              onClick={() => setLanguage('ru')}
            >
              俄文
            </button>
          </div>
        </div>

        <div className="cts-body">
          {searchText.trim() ? renderSearch() : renderTree()}
        </div>

        <footer className="cts-foot">
          <div className="cts-selected">
            {selected ? (
              <>已选：{selectedPathLabel}</>
            ) : (
              <span className="cts-selected-hint">
                请在树中点击带类型的叶子节点进行选择
              </span>
            )}
          </div>
          <div className="cts-actions">
            <button type="button" className="btn" onClick={onClose}>
              取消
            </button>
            <button
              type="button"
              className="btn primary"
              disabled={!selected}
              onClick={handleConfirm}
            >
              确认选择
            </button>
          </div>
        </footer>
      </div>
    </div>,
    document.body
  );
}
