/**
 * 全平台通用强类型基础契约（严禁在此目录编写业务计算公式或状态机判定，遵守 ADR-0006 瘦前端红线）。
 */

export const CURRENCIES = [
  'CNY',
  'RUB',
  'USD',
  'EUR',
  'SAR',
  'AED',
  'MYR',
  'THB',
  'VND',
  'IDR',
  'GBP',
] as const;

export type Currency = (typeof CURRENCIES)[number];

export type PlatformId = 'ozon' | 'wildberries' | 'yandex_market' | 'tiktok_shop' | 'noon';

export interface MoneyDto {
  amount: string;
  currency: Currency;
}

export type ApiErrorCode = 'timeout' | 'network' | 'server' | 'http' | 'validation' | 'unknown';

export interface ExecutionMeta {
  tenant_id: string;
  workspace_id: string;
  request_id?: string;
}

export function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function isCurrency(value: unknown): value is Currency {
  return typeof value === 'string' && CURRENCIES.some((item) => item === value);
}

export function isMoneyDto(value: unknown): value is MoneyDto {
  if (!isRecord(value)) {
    return false;
  }
  return typeof value.amount === 'string' && isCurrency(value.currency);
}

/** ApiError 选项类型（与 api.js ApiError 构造函数对齐） */
export interface ApiErrorOptions {
  status?: number | null;
  statusText?: string;
  kind?: ApiErrorCode;
  /** 后端原始错误响应体（如导入校验的 errors 数组），供上层逐字段展示 */
  body?: unknown;
}

/** 统一 API 错误类型（对齐 api.js 的 ApiError 类） */
export class ApiError extends Error {
  readonly status: number | null;
  readonly statusText: string;
  readonly kind: ApiErrorCode;
  readonly body: unknown;

  constructor(message: string, options: ApiErrorOptions = {}) {
    super(message);
    this.name = 'ApiError';
    this.status = options.status ?? null;
    this.statusText = options.statusText ?? '';
    this.kind = options.kind ?? 'unknown';
    this.body = options.body;
  }
}
