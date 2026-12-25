import { Badge as UiBadge, StatusBadge } from './components/ui/Badge.jsx';
import { Modal as UiModal } from './components/ui/Modal.jsx';
import { Drawer as UiDrawer } from './components/ui/Drawer.jsx';
import { ToastProvider as UiToastProvider, useToast as useUiToast } from './components/ui/Toast.jsx';
import { SafeImage as UiSafeImage } from './components/ui/SafeImage.jsx';

export function money(n, d = 2) {
  if (n == null || isNaN(n)) return '-';
  return Number(n).toLocaleString('zh-CN', {
    minimumFractionDigits: d,
    maximumFractionDigits: d,
  });
}

export function moneyRub(n, d = 2) {
  if (n == null || isNaN(n)) return '-';
  return `₽${Number(n).toLocaleString('zh-CN', {
    minimumFractionDigits: d,
    maximumFractionDigits: d,
  })}`;
}

export function moneyCny(n, d = 2) {
  if (n == null || isNaN(n)) return '-';
  return `¥${Number(n).toLocaleString('zh-CN', {
    minimumFractionDigits: d,
    maximumFractionDigits: d,
  })}`;
}

export function moneyBoth(rub, rate, d = 2) {
  if (rub == null || isNaN(rub)) return '-';
  if (!rate || rate <= 0) return moneyRub(rub, d);
  const cny = rub * rate;
  return (
    <>
      {moneyRub(rub, d)}
      <br />
      {moneyCny(cny, d)}
    </>
  );
}

export function moneyBoth2(cny, rate, profit_margin, d = 2) {
  if (cny == null || isNaN(cny)) return '-';
  if (!rate || rate <= 0) return moneyCny(cny, d);
  const rub = cny / rate;
  const profit = profit_margin != null ? cny * profit_margin : null;
  return (
    <>
      {moneyRub(rub, d)}
      <br />
      {moneyCny(cny, d)}
      {profit != null && (
        <>
          <br />
          {moneyCny(profit, d)}
        </>
      )}
    </>
  );
}

export function pct(n) {
  if (n == null || isNaN(n)) return '-';
  return `${Math.round(Number(n) * 100)}%`;
}

const STATUS_LABEL = {
  idle: '空闲',
  running: '采集中',
  done: '已完成',
  stopped: '已停止',
  pending: '待上架',
  listed: '已上架',
  archived: '已归档',
  failed: '失败',
};

export function Badge({ status, children, ...props }) {
  if (status) {
    return <StatusBadge status={status} label={STATUS_LABEL[status] || status} {...props} />;
  }
  return <UiBadge {...props}>{children}</UiBadge>;
}

export function Modal({ open, isOpen, ...props }) {
  return <UiModal isOpen={isOpen ?? open} {...props} />;
}

export function Drawer({ open, isOpen, ...props }) {
  return <UiDrawer isOpen={isOpen ?? open} {...props} />;
}

export const ToastProvider = UiToastProvider;
export const useToast = useUiToast;
export const SafeImage = UiSafeImage;
