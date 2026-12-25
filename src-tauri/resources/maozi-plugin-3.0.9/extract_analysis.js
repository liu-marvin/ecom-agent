const fs = require('fs');
const content = fs.readFileSync('content-scripts/content.js', 'utf-8');

// Helper: extract context around a pattern match
function extractContext(pattern, windowSize = 500) {
  const results = [];
  let idx = 0;
  while ((idx = content.indexOf(pattern, idx)) !== -1) {
    const start = Math.max(0, idx - 100);
    const end = Math.min(content.length, idx + windowSize);
    results.push({
      index: idx,
      before: content.substring(start, idx),
      match: pattern,
      after: content.substring(idx + pattern.length, end)
    });
    idx += pattern.length;
    if (results.length >= 2) break;
  }
  return results;
}

// Helper: extract a function definition by searching for its name
function extractFunction(fnName) {
  const patterns = [
    `const ${fnName}=`,
    `function ${fnName}(`,
    `var ${fnName}=`,
    `let ${fnName}=`,
    `"${fnName}"`,
    `'${fnName}'`
  ];
  
  for (const p of patterns) {
    const idx = content.indexOf(p);
    if (idx !== -1) {
      return content.substring(Math.max(0, idx - 50), Math.min(content.length, idx + 2000));
    }
  }
  return null;
}

// 1. Extract OZON API endpoints and data fetching logic
console.log('=== SECTION 1: OZON API ENDPOINTS ===');
const apiPatterns = [
  'seller-analytics/what_to_sell',
  'search-variant-model',
  'create-bundle-by-variant-id',
  'search-sku-base',
  'entrypoint-api.bx/page/json/v2',
  'x-o3-company-id',
  'x-o3-language',
  'api/site/seller-prototype',
  'api/v1/search',
  'api.maozierp.com',
  '/api.chrome/sku3',
  '/api.chrome/collect',
  '/api.chrome/check_data',
  '/api.selection.follow/import',
  'sc_company_id',
  'ozon_company_id'
];

apiPatterns.forEach(p => {
  const results = extractContext(p, 300);
  results.forEach(r => {
    console.log(`\n--- Pattern: "${p}" at index ${r.index} ---`);
    console.log(`  BEFORE: ...${r.before.slice(-200)}`);
    console.log(`  MATCH:  ${r.match}`);
    console.log(`  AFTER:  ${r.after.slice(0, 300)}...`);
  });
});

// 2. Extract data field definitions
console.log('\n\n=== SECTION 2: DATA FIELD DEFINITIONS ===');
const fieldPatterns = [
  'soldSum',
  'nullableRedemptionRate',
  'qtyViewPdp',
  'custom_click_rate',
  'nullableCreateDate',
  'custom_volume',
  'custom_weight',
  'category1',
  'category3',
  'category1Id',
  'category2Id',
  'category3Id',
  'brand',
  'без бренда',
  'views',
  'gmv',
  'sum_gmv'
];

fieldPatterns.forEach(p => {
  const results = extractContext(p, 200);
  results.forEach(r => {
    console.log(`\n--- Field: "${p}" at index ${r.index} ---`);
    console.log(`  CONTEXT: ...${r.before.slice(-100)}[${r.match}]${r.after.slice(0, 200)}...`);
  });
});

// 3. Extract UI component related code
console.log('\n\n=== SECTION 3: UI COMPONENTS ===');
const uiPatterns = [
  'FollowProductModal',
  'MutationObserver',
  'shadow',
  'ShadowRoot',
  'shadow-root',
  'wxt-shadow',
  'data-wxt-shadow',
  'isolatedElement',
  'shadowHost',
  'uiContainer',
  'onMount',
  'onRemove',
  'autoMount',
  'mount',
  'unmount'
];

uiPatterns.forEach(p => {
  const results = extractContext(p, 200);
  results.forEach(r => {
    console.log(`\n--- UI Pattern: "${p}" at index ${r.index} ---`);
    console.log(`  CONTEXT: ...${r.before.slice(-100)}[${r.match}]${r.after.slice(0, 200)}...`);
  });
});

// 4. Extract encryption and security code
console.log('\n\n=== SECTION 4: ENCRYPTION & SECURITY ===');
const securityPatterns = [
  'AES-CBC',
  'HMAC',
  'SHA-256',
  'CompressionStream',
  'gzip',
  'encrypted_data',
  'signature',
  'nonce',
  'compressed_size',
  'original_size',
  'compression_ratio',
  'processing_time',
  'crypto.subtle',
  'importKey',
  'encrypt',
  'sign'
];

securityPatterns.forEach(p => {
  const results = extractContext(p, 200);
  results.forEach(r => {
    console.log(`\n--- Security: "${p}" at index ${r.index} ---`);
    console.log(`  CONTEXT: ...${r.before.slice(-100)}[${r.match}]${r.after.slice(0, 200)}...`);
  });
});

// 5. Extract Chrome extension API usage
console.log('\n\n=== SECTION 5: CHROME API USAGE ===');
const chromePatterns = [
  'runtime.sendMessage',
  'runtime.onMessage',
  'tabs.query',
  'tabs.sendMessage',
  'tabs.create',
  'tabs.reload',
  'cookies.getAll',
  'storage.local.get',
  'storage.local.set',
  'storage.local.remove',
  'declarativeNetRequest',
  'content-security-policy',
  'scripting.executeScript',
  'CROSS_TAB_OZON_REQUEST',
  'OZON_SKU_API_REQUEST',
  'CHECK_SELLER_TAB',
  'REFRESH_SELLER_TAB',
  'TEST_SELLER_TAB_COMMUNICATION',
  'GET_COOKIES',
  'API_REQUEST',
  'OPEN_NEW_TAB',
  'UPDATE_LOGIN_STATUS',
  'GET_TARGET_STORAGE',
  'PING_TEST'
];

chromePatterns.forEach(p => {
  const results = extractContext(p, 200);
  results.forEach(r => {
    console.log(`\n--- Chrome API: "${p}" at index ${r.index} ---`);
    console.log(`  CONTEXT: ...${r.before.slice(-100)}[${r.match}]${r.after.slice(0, 200)}...`);
  });
});

// 6. Extract form and batch operation code
console.log('\n\n=== SECTION 6: FORM & BATCH OPERATIONS ===');
const formPatterns = [
  'followProductFormMemory',
  'offer_id',
  'batchSetPrice',
  'batchSetOldPrice',
  'batchSetWeight',
  'batchSetDimensions',
  'batchGenerateBarcode',
  'maozierp-offerid-generation-rule',
  'maozierp-batch-price-value',
  'maozierp-offerid-custom-prefix',
  'watermark_id',
  'shop_ids',
  'follow_type',
  'image_order',
  'brand',
  'model_id',
  'floating_price',
  'custom_barcode',
  'custom_dimensions',
  'old_price',
  'sell_price',
  'price',
  'sku',
  'cover_image',
  'searchable_text',
  'tableData',
  'shopList',
  'watermarkList',
  'selectedCurrency',
  'importAllSku',
  'isLoadingVariants',
  'exchangeRateList',
  'ozonUserCurrency',
  'currentCurrencySymbol',
  'ozonUserCurrencySymbol',
  'validateFields',
  'rows',
  'fixed',
  'multiple',
  'system',
  'custom_prefix',
  'source_sku',
  'prefix_sku',
  'copy',
  'none',
  'shuffle',
  'main_fixed',
  'hand',
  'api'
];

formPatterns.forEach(p => {
  const results = extractContext(p, 150);
  results.forEach(r => {
    console.log(`\n--- Form: "${p}" at index ${r.index} ---`);
    console.log(`  CONTEXT: ...${r.before.slice(-80)}[${r.match}]${r.after.slice(0, 150)}...`);
  });
});

// 7. Extract currency and exchange rate code
console.log('\n\n=== SECTION 7: CURRENCY & EXCHANGE RATE ===');
const currencyPatterns = [
  'CNY',
  'RUB',
  'USD',
  'EUR',
  'BYN',
  'KZT',
  'exchangeRate',
  'exchangeRateList',
  'currency',
  'currencySymbol',
  '人民币',
  '卢布',
  '美元',
  '欧元'
];

currencyPatterns.forEach(p => {
  const results = extractContext(p, 150);
  results.forEach(r => {
    console.log(`\n--- Currency: "${p}" at index ${r.index} ---`);
    console.log(`  CONTEXT: ...${r.before.slice(-80)}[${r.match}]${r.after.slice(0, 150)}...`);
  });
});

// 8. Extract data collection code (1688, etc.)
console.log('\n\n=== SECTION 8: DATA COLLECTION ===');
const collectPatterns = [
  'collect_from',
  'dom_parser',
  'goods_id',
  'goods_name',
  'productPackInfo',
  'skus',
  'attributes',
  'images',
  'video',
  'description',
  'update_sales',
  'update_rich',
  'update_variant',
  'variant_v2',
  'variantId',
  'richAnnotationJson',
  'widgetStates',
  'webDescription',
  'layout_container',
  'pdpPage2column',
  'layout_page_index'
];

collectPatterns.forEach(p => {
  const results = extractContext(p, 150);
  results.forEach(r => {
    console.log(`\n--- Collect: "${p}" at index ${r.index} ---`);
    console.log(`  CONTEXT: ...${r.before.slice(-80)}[${r.match}]${r.after.slice(0, 150)}...`);
  });
});

// 9. Extract login and auth code
console.log('\n\n=== SECTION 9: LOGIN & AUTH ===');
const authPatterns = [
  'maozierp-token',
  'Bearer',
  'Plugin-Version',
  'Client',
  'plugin',
  'code',
  'msg',
  'success',
  'error',
  'login',
  'isLogin',
  'checkLogin',
  'wb.maozierp.com',
  'ozon.maozierp.com',
  'UPDATE_LOGIN_STATUS'
];

authPatterns.forEach(p => {
  const results = extractContext(p, 150);
  results.forEach(r => {
    console.log(`\n--- Auth: "${p}" at index ${r.index} ---`);
    console.log(`  CONTEXT: ...${r.before.slice(-80)}[${r.match}]${r.after.slice(0, 150)}...`);
  });
});

// 10. Extract popup code
console.log('\n\n=== SECTION 10: POPUP CODE ===');
const popupContent = fs.readFileSync('chunks/popup-CyigLZrt.js', 'utf-8');
const popupPatterns = [
  'maozierp-token',
  'isLogin',
  'checkLogin',
  'determineHref',
  'wildberries.ru',
  'ozon.ru',
  'wb.maozierp.com',
  'ozon.maozierp.com',
  'maozierp.com',
  'API_REQUEST',
  'login',
  'href',
  'token',
  'storage.local.get'
];

popupPatterns.forEach(p => {
  let idx = 0;
  let found = false;
  while ((idx = popupContent.indexOf(p, idx)) !== -1) {
    if (!found) {
      found = true;
      const start = Math.max(0, idx - 100);
      const end = Math.min(popupContent.length, idx + 300);
      console.log(`\n--- Popup: "${p}" at index ${idx} ---`);
      console.log(`  CONTEXT: ...${popupContent.substring(start, idx)}[${p}]${popupContent.substring(idx + p.length, end)}...`);
    }
    idx += p.length;
  }
});
