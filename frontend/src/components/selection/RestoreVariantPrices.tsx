type Variant = {
  sku?: string | number;
  offer_id?: string;
  price?: number | string;
  old_price?: number | string;
};

type Props = {
  currency?: string;
  collected: Variant[];
  variants: Variant[];
  apply: (rows: Variant[]) => void;
};

// 只在用户确认后恢复同一货号的采集值；不能按行号对齐或将卢布填入其他币种。
export function RestoreVariantPrices({ currency, collected, variants, apply }: Props) {
  if ((currency || 'RUB') !== 'RUB') return null;
  const prices = new Map<string, Variant>();
  for (const row of collected) {
    const key = String(row.sku || row.offer_id || '').trim();
    if (key && row.price) prices.set(key, row);
  }
  let matched = 0;
  const next = variants.map((row) => {
    const source = prices.get(String(row.sku || row.offer_id || '').trim());
    if (!source) return row;
    matched++;
    return { ...row, price: source.price, old_price: source.old_price ?? '' };
  });
  return (
    <button
      type="button"
      className="btn xs"
      disabled={!matched}
      title={
        matched
          ? '按 SKU 匹配已采集的最低跟卖价（卢布）'
          : '没有匹配的最低跟卖价，请先在商品列表深度采集后重新打开'
      }
      onClick={() => {
        if (
          window.confirm(
            `将覆盖 ${matched} 个 SKU 的售价和划线价（₽），未采到划线价的将清空该项。其余 ${variants.length - matched} 行保持不变。确认恢复？`,
          )
        ) {
          apply(next);
        }
      }}
    >
      按货号恢复最低跟卖价（{matched}/{variants.length}）
    </button>
  );
}
