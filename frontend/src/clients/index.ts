/**
 * 强类型后端 API 客户端出口（瘦前端边界：所有业务数据与操作必须经此调用后端，禁止直连三方接口）。
 */

export * from '../contracts/common';
export * from '../contracts/selection';
export * from './selectionClient';
