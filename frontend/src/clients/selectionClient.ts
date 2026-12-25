/**
 * 选品系统强类型 API 客户端（Phase 2～4）
 * 统一超时控制（默认 15s）与强类型错误抛出，不改动存量 api.js。
 * 所有业务数据与操作必须经此调用后端，禁止直连三方接口（ADR-0006 瘦前端红线）。
 */

import { ApiError, isRecord } from '../contracts/common';
import type {
  BlueOceanDetailDto,
  DualBasisPricingResultDto,
  ImportPolicyResponseDto,
  ManualOverrideRequestDto,
  ManualOverrideResponseDto,
  PolicyImportRequestDto,
  PolicyMutationResponseDto,
  PricingUpdateRequestDto,
  RejectionListPageDto,
  RejectionListQueryDto,
  SelectionPolicyDto,
  SelectionPolicyListResponseDto,
  TaskFunnelSummaryDto,
} from '../contracts/selection';
import {
  isBlueOceanDetail,
  isDualBasisPricingResult,
  isImportPolicyResponse,
  isRejectionListPage,
  isSelectionPolicyDto,
  isSelectionPolicyListResponse,
  isTaskFunnelSummary,
} from '../contracts/selection';

const BASE = '/api';
const DEFAULT_TIMEOUT_MS = 15000;

type QueryParams = Record<string, string | number | boolean | undefined>;
type Guard<T> = (value: unknown) => value is T;

function isPolicyMutationResponse(value: unknown): value is PolicyMutationResponseDto {
  if (!isRecord(value)) return false;
  return typeof value.policy_id === 'string' && typeof value.builtin === 'boolean';
}

function isDeletePolicyResponse(value: unknown): value is { deleted: string } {
  if (!isRecord(value)) return false;
  return typeof value.deleted === 'string';
}

function isManualOverrideResponse(value: unknown): value is ManualOverrideResponseDto {
  if (!isRecord(value)) return false;
  return typeof value.ok === 'boolean' && typeof value.rescued_product_id === 'number';
}

async function parseErrorResponse(res: Response): Promise<{ detail: string; body: unknown }> {
  let rawText = '';
  try {
    rawText = await res.text();
  } catch {
    return { detail: '', body: undefined };
  }
  let errorBody: unknown;
  try {
    errorBody = JSON.parse(rawText);
  } catch {
    errorBody = undefined;
  }
  if (isRecord(errorBody)) {
    const errorText = errorBody.error;
    const messageText = errorBody.message;
    const detail =
      typeof errorText === 'string'
        ? errorText
        : typeof messageText === 'string'
          ? messageText
          : '';
    if (detail) {
      return { detail, body: errorBody };
    }
  }
  return { detail: rawText.slice(0, 200), body: errorBody };
}

/**
 * 内部请求封装：统一超时、只读一次响应流避免 Body 已消费异常，并附加运行期类型收窄。
 */
async function request<T>(
  method: string,
  path: string,
  guard: Guard<T>,
  body?: unknown,
  options: { timeout?: number; params?: QueryParams } = {},
): Promise<T> {
  const timeout = options.timeout ?? DEFAULT_TIMEOUT_MS;
  const headers: Record<string, string> = {};
  const opts: RequestInit = { method, headers };

  let targetPath = path;
  if (options.params) {
    const q = new URLSearchParams();
    for (const [k, v] of Object.entries(options.params)) {
      if (v !== undefined && v !== null && v !== '') {
        q.set(k, String(v));
      }
    }
    const qs = q.toString();
    if (qs) targetPath += (targetPath.includes('?') ? '&' : '?') + qs;
  }

  if (body !== undefined) {
    headers['Content-Type'] = 'application/json';
    opts.body = JSON.stringify(body);
  }

  const controller = new AbortController();
  const timer = timeout > 0 ? setTimeout(() => controller.abort(), timeout) : null;
  opts.signal = controller.signal;

  try {
    const res = await fetch(BASE + targetPath, opts);
    if (!res.ok) {
      const { detail, body: errorBody } = await parseErrorResponse(res);
      const isServer = res.status >= 500;
      const message = `请求失败（${res.status} ${res.statusText || ''}${detail ? `：${detail}` : ''}）`;
      throw new ApiError(message, {
        status: res.status,
        statusText: res.statusText ?? '',
        kind: isServer ? 'server' : 'http',
        body: errorBody,
      });
    }

    const data: unknown = await res.json().catch(() => ({}));
    if (!guard(data)) {
      throw new ApiError('响应数据格式非法，无法校验后端返回结构', {
        kind: 'server',
        body: data,
      });
    }
    return data;
  } catch (e: unknown) {
    if (e instanceof ApiError) throw e;
    if (e instanceof DOMException && e.name === 'AbortError') {
      throw new ApiError(`请求超时（约 ${Math.round(timeout / 1000)} 秒），请检查网络或后端服务`, {
        kind: 'timeout',
      });
    }
    throw new ApiError(e instanceof Error ? e.message : '网络异常，无法连接服务器', {
      kind: 'network',
    });
  } finally {
    if (timer !== null) clearTimeout(timer);
  }
}

// ========== Phase 2：双口径核价 ==========

/** 实时核价：更新商品定价参数并返回双口径对照结果 */
export async function updateProductPricing(
  productId: number,
  body: PricingUpdateRequestDto,
): Promise<DualBasisPricingResultDto> {
  return request('POST', `/products/${productId}/pricing`, isDualBasisPricingResult, body, {
    timeout: DEFAULT_TIMEOUT_MS,
  });
}

// ========== Phase 3：策略包 CRUD 与导入导出 ==========

/** 列出策略包（内置 + 自定义摘要） */
export async function listSelectionPolicies(
  platform = 'ozon',
): Promise<SelectionPolicyListResponseDto> {
  return request('GET', '/selection/policies', isSelectionPolicyListResponse, undefined, {
    params: { platform },
  });
}

/** 新建/克隆自定义策略包 */
export async function createSelectionPolicy(
  policy: SelectionPolicyDto,
): Promise<PolicyMutationResponseDto> {
  return request('POST', '/selection/policies', isPolicyMutationResponse, policy);
}

/** 更新自定义策略包（内置策略会返回 400） */
export async function updateSelectionPolicy(
  policyId: string,
  policy: SelectionPolicyDto,
): Promise<PolicyMutationResponseDto> {
  return request(
    'PUT',
    `/selection/policies/${encodeURIComponent(policyId)}`,
    isPolicyMutationResponse,
    policy,
  );
}

/** 删除自定义策略包（内置策略会返回 400） */
export async function deleteSelectionPolicy(policyId: string): Promise<{ deleted: string }> {
  return request(
    'DELETE',
    `/selection/policies/${encodeURIComponent(policyId)}`,
    isDeletePolicyResponse,
  );
}

/** 获取策略包导出下载 URL（前端可直接 a[download]） */
export function getExportPolicyDownloadUrl(policyId: string): string {
  return `/api/selection/policies/${encodeURIComponent(policyId)}/export`;
}

/** 读取策略导出 JSON（供克隆与阈值展示），带 15s 超时与类型守卫收窄 */
export async function exportSelectionPolicy(policyId: string): Promise<SelectionPolicyDto> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), DEFAULT_TIMEOUT_MS);
  try {
    const res = await fetch(getExportPolicyDownloadUrl(policyId), { signal: controller.signal });
    if (!res.ok) {
      const { detail } = await parseErrorResponse(res);
      throw new ApiError(`策略导出失败（${res.status}${detail ? `：${detail}` : ''}）`, {
        status: res.status,
        kind: res.status >= 500 ? 'server' : 'http',
      });
    }
    const parsed: unknown = JSON.parse(await res.text());
    if (!isSelectionPolicyDto(parsed)) {
      throw new ApiError('策略导出内容格式非法', { kind: 'server' });
    }
    return parsed;
  } catch (e: unknown) {
    if (e instanceof ApiError) throw e;
    if (e instanceof DOMException && e.name === 'AbortError') {
      throw new ApiError('策略导出超时，请稍后重试', { kind: 'timeout' });
    }
    throw new ApiError(e instanceof Error ? e.message : '策略导出失败', { kind: 'network' });
  } finally {
    clearTimeout(timer);
  }
}

/**
 * 导入策略包：后端 400 会返回 `{ success:false, errors: string[] }` 逐字段中文错误。
 * 此处把错误清单作为普通返回值交上层展示，而不是抛异常丢失响应体。
 */
export async function importSelectionPolicy(
  payload: PolicyImportRequestDto,
): Promise<ImportPolicyResponseDto> {
  try {
    return await request<ImportPolicyResponseDto>(
      'POST',
      '/selection/policies/import',
      isImportPolicyResponse,
      payload,
    );
  } catch (e: unknown) {
    if (e instanceof ApiError && isRecord(e.body)) {
      const rawErrors = e.body.errors;
      if (Array.isArray(rawErrors)) {
        return {
          success: false,
          errors: rawErrors.filter((item: unknown): item is string => typeof item === 'string'),
        };
      }
      const errorText = e.body.error;
      if (typeof errorText === 'string') {
        return { success: false, errors: [errorText] };
      }
    }
    throw e;
  }
}

// ========== Phase 4：拦截池仓储、漏斗统计与人工捞回 ==========

/** 获取任务漏斗统计 */
export async function getTaskFunnel(taskId: number): Promise<TaskFunnelSummaryDto> {
  return request('GET', `/tasks/${taskId}/funnel`, isTaskFunnelSummary);
}

/** 查询拦截列表（支持分页、筛选、排序） */
export async function listTaskRejections(
  taskId: number,
  query: RejectionListQueryDto = {},
): Promise<RejectionListPageDto> {
  const params: QueryParams = {
    stage: query.stage,
    reject_code: query.reject_code,
    overridden: query.overridden,
    redesign_only: query.redesign_only,
    sort_by: query.sort_by,
    sort_order: query.sort_order,
    page: query.page,
    page_size: query.page_size,
  };
  return request('GET', `/tasks/${taskId}/rejections`, isRejectionListPage, undefined, { params });
}

/** 人工推翻捞回 */
export async function overrideRejection(
  rejectionId: number,
  body: ManualOverrideRequestDto,
): Promise<ManualOverrideResponseDto> {
  return request('POST', `/rejections/${rejectionId}/override`, isManualOverrideResponse, body);
}

// ========== Phase 4：蓝海评分详情 ==========

/** 获取商品蓝海评分详情（供 BlueOceanBadge 点击展示） */
export async function getBlueOceanDetail(productId: number): Promise<BlueOceanDetailDto> {
  return request('GET', `/products/${productId}/blue-ocean`, isBlueOceanDetail);
}
