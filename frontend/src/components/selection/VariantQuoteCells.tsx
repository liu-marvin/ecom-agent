type Quote = {
  quote_status?: string;
  follow_lowest_price?: number;
  follow_checked_at?: string;
  purchase_price?: number;
  profit_cny?: number;
  margin?: number;
  source_link?: string;
  source_spec?: string;
  cardPrice?: number;
  blackPrice?: number;
};
type Props = {
  quote?: Quote;
  row: { price?: string | number; purchase_price?: string | number };
  currency?: string;
};

export function VariantQuoteCells({ quote, row, currency }: Props) {
  const same =
    (!currency || currency === 'RUB') &&
    Number(row.price) === quote?.follow_lowest_price &&
    Number(row.purchase_price) === quote?.purchase_price;
  const tip = [
    '黑标 ₽' + (quote?.blackPrice ?? '—'),
    '卡价 ₽' + (quote?.cardPrice ?? '—'),
    quote?.follow_checked_at,
  ].join(' · ');
  return (
    <>
      <td className="num" title={tip}>
        {quote?.follow_lowest_price ?? '未取得'}
      </td>
      <td className="num" title={quote?.source_spec}>
        {quote?.profit_cny == null || quote.margin == null
          ? quote?.quote_status || '待深度采集'
          : same
            ? '¥' + quote.profit_cny.toFixed(2) + ' / ' + (quote.margin * 100).toFixed(1) + '%'
            : '价格变化，待复核'}
        {quote?.source_link?.startsWith('https://') && (
          <a href={quote.source_link} target="_blank" rel="noreferrer">
            {' '}
            查看货源
          </a>
        )}
      </td>
    </>
  );
}
