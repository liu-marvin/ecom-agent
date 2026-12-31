/**
 * 策略包导入导出弹窗：列表查看、导出下载、拖拽/粘贴导入（直接展示后端中文错误数组）、
 * 基于内置策略克隆、删除自定义策略。
 *
 * 严格 TypeScript：零 any、零非空断言；所有策略数据经强类型 client 调用后端，
 * 前端不做任何业务计算（ADR-0006 瘦前端红线）。
 */
import { type DragEvent, useCallback, useEffect, useState } from 'react';
import { createPortal } from 'react-dom';
import {
  createSelectionPolicy,
  deleteSelectionPolicy,
  exportSelectionPolicy,
  getExportPolicyDownloadUrl,
  importSelectionPolicy,
  listSelectionPolicies,
} from '../../clients/selectionClient';
import {
  isSelectionPolicyDto,
  type PolicyImportRequestDto,
  type SelectionPolicySummaryDto,
} from '../../contracts/selection';
import NewPolicyForm from './NewPolicyForm';

export interface PolicyImportExportModalProps {
  open: boolean;
  onClose: () => void;
  platform?: string;
  /** 策略列表发生增删改后通知父级刷新（如 PolicyPicker 下拉） */
  onChanged?: () => void;
}

type ModalTab = 'list' | 'import' | 'create';

export default function PolicyImportExportModal({
  open,
  onClose,
  platform = 'ozon',
  onChanged,
}: PolicyImportExportModalProps) {
  const [activeTab, setActiveTab] = useState<ModalTab>('list');
  const [policies, setPolicies] = useState<SelectionPolicySummaryDto[]>([]);
  const [listLoading, setListLoading] = useState(false);
  const [listError, setListError] = useState('');
  const [importText, setImportText] = useState('');
  const [importing, setImporting] = useState(false);
  const [importErrors, setImportErrors] = useState<string[]>([]);
  const [importSuccess, setImportSuccess] = useState('');
  const [busyPolicyId, setBusyPolicyId] = useState('');
  const [actionError, setActionError] = useState('');

  const loadPolicies = useCallback(() => {
    setListLoading(true);
    setListError('');
    listSelectionPolicies(platform)
      .then((res) => setPolicies(res.items))
      .catch((e: unknown) => {
        setListError(e instanceof Error ? e.message : '策略列表加载失败');
      })
      .finally(() => setListLoading(false));
  }, [platform]);

  const handleCreated = useCallback(() => {
    loadPolicies();
    onChanged?.();
    setActiveTab('list');
  }, [loadPolicies, onChanged]);

  useEffect(() => {
    if (open) {
      loadPolicies();
      setActiveTab('list');
    }
  }, [open, loadPolicies]);

  useEffect(() => {
    if (!open) {
      setImportText('');
      setImportErrors([]);
      setImportSuccess('');
      setActionError('');
    }
  }, [open]);

  const handleExport = (policyId: string) => {
    const link = document.createElement('a');
    link.href = getExportPolicyDownloadUrl(policyId);
    link.download = `${policyId}.policy.json`;
    document.body.appendChild(link);
    link.click();
    link.remove();
  };

  const handleClone = async (policyId: string) => {
    setBusyPolicyId(policyId);
    setActionError('');
    try {
      const base = await exportSelectionPolicy(policyId);
      const suffix = Date.now().toString(36);
      const cloned = {
        ...base,
        policy_id: `${base.policy_id}-copy-${suffix}`,
        name: `${base.name}（副本）`,
        builtin: false,
      };
      await createSelectionPolicy(cloned);
      loadPolicies();
      onChanged?.();
    } catch (e: unknown) {
      setActionError(e instanceof Error ? e.message : '克隆策略失败');
    } finally {
      setBusyPolicyId('');
    }
  };

  const handleDelete = async (policyId: string) => {
    if (!window.confirm(`确定删除自定义策略「${policyId}」吗？内置策略不可删除。`)) return;
    setBusyPolicyId(policyId);
    setActionError('');
    try {
      await deleteSelectionPolicy(policyId);
      loadPolicies();
      onChanged?.();
    } catch (e: unknown) {
      setActionError(e instanceof Error ? e.message : '删除策略失败');
    } finally {
      setBusyPolicyId('');
    }
  };

  const handleDrop = async (event: DragEvent<HTMLTextAreaElement>) => {
    event.preventDefault();
    const file = event.dataTransfer.files.item(0);
    if (!file) return;
    try {
      setImportText(await file.text());
      setImportErrors([]);
      setImportSuccess('');
    } catch (e: unknown) {
      setActionError(e instanceof Error ? e.message : '读取文件失败');
    }
  };

  const handleImport = async () => {
    const trimmed = importText.trim();
    if (!trimmed) {
      setImportErrors(['请先粘贴 JSON 或将 .json 文件拖入下方文本框']);
      setImportSuccess('');
      return;
    }

    let payload: PolicyImportRequestDto = trimmed;
    try {
      const parsed: unknown = JSON.parse(trimmed);
      if (typeof parsed === 'string' || isSelectionPolicyDto(parsed)) {
        payload = parsed;
      }
    } catch {
      // 非法 JSON 文本或残缺字段统一交由后端解析并返回逐字段中文校验错误
      payload = trimmed;
    }

    setImporting(true);
    setImportErrors([]);
    setImportSuccess('');
    try {
      const result = await importSelectionPolicy(payload);
      if (result.success) {
        setImportSuccess('导入成功，策略已入库');
        setImportText('');
        loadPolicies();
        onChanged?.();
      } else {
        setImportErrors(Array.from(new Set(result.errors ?? ['导入失败，后端未返回具体原因'])));
      }
    } catch (e: unknown) {
      setActionError(e instanceof Error ? e.message : '导入请求失败');
    } finally {
      setImporting(false);
    }
  };

  if (!open) return null;

  return createPortal(
    <div className="policy-modal-backdrop">
      <div
        className={`policy-modal ${activeTab === 'create' ? 'policy-modal--wide' : ''}`}
        role="dialog"
        aria-modal="true"
        aria-label="策略包管理"
      >
        <div className="policy-modal-head">
          <h3>策略包管理</h3>
          <button type="button" className="policy-modal-close" onClick={onClose} aria-label="关闭">
            ×
          </button>
        </div>

        <div className="policy-modal-tabs">
          <button
            type="button"
            className={`policy-modal-tab ${activeTab === 'list' ? 'policy-modal-tab-active' : ''}`}
            onClick={() => setActiveTab('list')}
          >
            策略列表
          </button>
          <button
            type="button"
            className={`policy-modal-tab ${activeTab === 'import' ? 'policy-modal-tab-active' : ''}`}
            onClick={() => setActiveTab('import')}
          >
            导入 JSON
          </button>
          <button
            type="button"
            className={`policy-modal-tab ${activeTab === 'create' ? 'policy-modal-tab-active' : ''}`}
            onClick={() => setActiveTab('create')}
          >
            新建策略包
          </button>
        </div>

        <div className="policy-modal-body">
          {activeTab === 'list' && (
            <section className="policy-modal-section">
              <h4>全部策略</h4>
              {listLoading ? (
                <p className="policy-modal-hint">加载中…</p>
              ) : listError ? (
                <p className="policy-modal-error" role="alert">
                  {listError}
                </p>
              ) : policies.length === 0 ? (
                <p className="policy-modal-hint">暂无策略，请导入、克隆内置策略或新建策略包</p>
              ) : (
                <ul className="policy-modal-list">
                  {policies.map((item) => (
                    <li key={item.policy_id} className="policy-modal-item">
                      <div className="policy-modal-item-info">
                        <strong>{item.name}</strong>
                        <span className="policy-modal-item-id">{item.policy_id}</span>
                        <span className="policy-modal-item-meta">
                          {item.builtin ? '内置' : '自定义'} · {item.gates_count} 条门禁 ·{' '}
                          {item.platform}
                        </span>
                      </div>
                      <div className="policy-modal-item-actions">
                        <button type="button" onClick={() => handleExport(item.policy_id)}>
                          导出
                        </button>
                        <button
                          type="button"
                          disabled={busyPolicyId !== ''}
                          onClick={() => handleClone(item.policy_id)}
                        >
                          克隆
                        </button>
                        {!item.builtin ? (
                          <button
                            type="button"
                            className="policy-modal-btn-danger"
                            disabled={busyPolicyId !== ''}
                            onClick={() => handleDelete(item.policy_id)}
                          >
                            删除
                          </button>
                        ) : null}
                      </div>
                    </li>
                  ))}
                </ul>
              )}
            </section>
          )}
          {activeTab === 'import' && (
            <section className="policy-modal-section">
              <h4>导入策略 JSON</h4>
              <textarea
                className="policy-modal-textarea"
                value={importText}
                placeholder="粘贴策略导出的 JSON，或将 .json 文件拖到此处"
                rows={8}
                onChange={(event) => setImportText(event.target.value)}
                onDrop={handleDrop}
                onDragOver={(event) => event.preventDefault()}
              />
              {importErrors.length > 0 ? (
                <ul className="policy-modal-errors" role="alert">
                  {importErrors.map((message) => (
                    <li key={message}>{message}</li>
                  ))}
                </ul>
              ) : null}
              {importSuccess ? <p className="policy-modal-success">{importSuccess}</p> : null}
              {actionError ? (
                <p className="policy-modal-error" role="alert">
                  {actionError}
                </p>
              ) : null}
              <button
                type="button"
                className="policy-modal-import-btn"
                disabled={importing}
                onClick={handleImport}
              >
                {importing ? '导入中…' : '导入策略'}
              </button>
            </section>
          )}
          {activeTab === 'create' && (
            <NewPolicyForm
              open={true}
              embedded={true}
              onClose={() => setActiveTab('list')}
              onCreated={handleCreated}
              platform={platform}
            />
          )}
        </div>
      </div>
    </div>,
    document.body,
  );
}
