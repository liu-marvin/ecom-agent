import test from 'node:test';
import assert from 'node:assert/strict';

import { collectedRichImages, deriveRichContent } from './richContent.js';

// sku 5668052528 真实落库形态：描述区是整张营销长图，没有文字正文。
const NATIVE_RICH = {
  content: [
    {
      blocks: [
        {
          img: {
            alt: '',
            src: 'https://ir-20.ozonstatic.cn/s3/multimedia-1-7/7187748631.jpg',
            srcMobile: 'https://ir-20.ozonstatic.cn/s3/multimedia-1-7/7187748631.jpg',
          },
          imgLink: '',
        },
      ],
      type: 'roll',
      widgetName: 'raShowcase',
    },
    {
      blocks: [
        {
          img: { src: 'https://ir-20.ozonstatic.cn/s3/multimedia-1-a/7187748634.jpg' },
          imgLink: '',
        },
      ],
      type: 'roll',
      widgetName: 'raShowcase',
    },
  ],
  version: 0.3,
  trackingInfo: { internal: true },
};

test('原生富块必须预填进「JSON 富内容」（事故复现）', () => {
  const product = { rich_description: JSON.stringify(NATIVE_RICH) };
  const text = deriveRichContent(product);
  assert.ok(text.trim(), '修复前此处恒为空串');
  const rc = JSON.parse(text);
  assert.equal(rc.content.length, 2);
  assert.equal(rc.version, 0.3);
  assert.equal(rc.trackingInfo, undefined, '内部字段不能透传进上架载荷');
});

test('原生富块里的图片能被「采集描述」预览（事故复现）', () => {
  const images = collectedRichImages(JSON.stringify(NATIVE_RICH));
  assert.equal(images.length, 2, '修复前只认 {kind:"images"}，此处返回 0');
  assert.match(images[0], /7187748631\.jpg$/);
});

test('富描述为已解析对象（非 JSON 字符串）时同样可用', () => {
  assert.equal(collectedRichImages(NATIVE_RICH).length, 2);
  assert.equal(JSON.parse(deriveRichContent({ rich_description: NATIVE_RICH })).version, 0.3);
});

test('纯图兜底形态生成 raShowcase/roll 图片块并去重', () => {
  const raw = {
    kind: 'images',
    images: [
      'https://ir-20.ozonstatic.cn/s3/a.jpg',
      'https://ir-20.ozonstatic.cn/s3/a.jpg?x=1',
      'https://ir-20.ozonstatic.cn/s3/b.jpg',
    ],
    html: '<img />',
  };
  const blocks = JSON.parse(deriveRichContent({ rich_description: raw })).content[0].blocks;
  assert.equal(blocks.length, 2, '同图不同查询串应去重');
  assert.equal(blocks[0].img.src, 'https://ir-20.ozonstatic.cn/s3/a.jpg');
  assert.equal(blocks[0].img.positionMobile, 'width_full');
  assert.equal(collectedRichImages(raw).length, 2);
});

test('纯 URL 数组形态也能预览', () => {
  const raw = ['https://ir-20.ozonstatic.cn/s3/a.jpg', 'not-a-url', ''];
  assert.deepEqual(collectedRichImages(raw), ['https://ir-20.ozonstatic.cn/s3/a.jpg']);
});

test('后端已注入 rich_content 时原样保留，不被采集值覆盖', () => {
  const rc = { content: [{ widgetName: 'userEdited' }] };
  assert.equal(
    deriveRichContent({ rich_content: rc, rich_description: NATIVE_RICH }),
    JSON.stringify(rc, null, 2)
  );
  assert.equal(deriveRichContent({ rich_content: ' {"content":[]}' }), ' {"content":[]}');
});

test('空值 / 非法 JSON / 空富块都不生成空壳', () => {
  for (const raw of ['', 'not-json', {}, { content: [] }, { images: [] }]) {
    assert.equal(deriveRichContent({ rich_description: raw }), '');
  }
  assert.deepEqual(collectedRichImages('not-json'), []);
  assert.equal(deriveRichContent(null), '');
});

// ── 2026-11-08 Ozon 内容审核红线回归（商品被批量封锁事故）──
import { sanitizeRichJson, stripUrlsFromText, auditRichContentText, isOzonMediaUrl } from './richContent.js';

const FAST_FIX = 'https://fast-fix.ru/ozon.ru/docs/?doc_id=8f7cdd6f';

test('站外文档链接必须从富内容正文剥离', () => {
  const r = stripUrlsFromText(`Инструкция: ${FAST_FIX}`);
  assert.equal(r.removed, 1);
  assert.ok(!r.text.includes('fast-fix'));
  assert.ok(r.text.startsWith('Инструкция'));
});

test('富内容净化保留 Ozon CDN 图，删掉第三方图块与站外 imgLink', () => {
  const rc = {
    content: [
      {
        widgetName: 'raShowcase',
        blocks: [
          {
            img: {
              src: 'https://ir-20.ozonstatic.cn/s3/a.jpg',
              srcMobile: 'https://ir-20.ozonstatic.cn/s3/a.jpg',
            },
            imgLink: '',
          },
          {
            img: {
              src: 'https://third.example.com/b.jpg',
              srcMobile: 'https://third.example.com/b.jpg',
            },
            imgLink: 'https://evil.example.com/buy',
          },
        ],
      },
    ],
  };
  const { value, report } = sanitizeRichJson(rc);
  assert.equal(value.content[0].blocks.length, 1, '只留 Ozon CDN 图块');
  assert.equal(value.content[0].blocks[0].img.src, 'https://ir-20.ozonstatic.cn/s3/a.jpg');
  assert.ok(report.removedMedia >= 3);
  assert.equal(report.removedBlocks, 1);
});

test('富内容审计能报出站外链接与非 Ozon CDN 图片', () => {
  const audit = auditRichContentText(
    JSON.stringify({
      content: [
        { text: `Скачать инструкцию ${FAST_FIX}`, img: { src: 'https://third.example.com/b.jpg' } },
      ],
    })
  );
  assert.ok(audit.externalLinks >= 1);
  assert.ok(audit.foreignImages >= 1);
});

test('isOzonMediaUrl 只认 Ozon 自有 CDN', () => {
  assert.equal(isOzonMediaUrl('https://ir-20.ozonstatic.cn/s3/a.jpg'), true);
  assert.equal(isOzonMediaUrl('https://cdn1.ozone.ru/x.jpg'), true);
  assert.equal(isOzonMediaUrl('https://third.example.com/b.jpg'), false);
});

test('从竞品富块派生富内容时自动剥离外链', () => {
  const product = {
    rich_description: JSON.stringify({
      content: [
        {
          widgetName: 'raTextBlock',
          text: { items: [{ type: 'text', content: `Скачать инструкцию ${FAST_FIX}` }] },
        },
        {
          widgetName: 'raShowcase',
          blocks: [{ img: { src: 'https://ir-20.ozonstatic.cn/s3/a.jpg' }, imgLink: '' }],
        },
      ],
      version: 0.3,
    }),
  };
  const text = deriveRichContent(product);
  assert.ok(!text.includes('fast-fix'));
  assert.ok(text.includes('ir-20.ozonstatic.cn'));
});

// ── ir-20.ozonstatic.cn 是 Ozon 中国区自有 CDN，不能误判/误删（用户纠正）──
test('真实 FM 套件富内容：3 张 ir-20.ozonstatic.cn 图全部保留，审计零风险', () => {
  const imgs = [
    'https://ir-20.ozonstatic.cn/s3/multimedia-1-9/9820819701.jpg',
    'https://ir-20.ozonstatic.cn/s3/multimedia-1-s/9820820332.jpg',
    'https://ir-20.ozonstatic.cn/s3/multimedia-1-g/9820820428.jpg',
  ];
  const rc = {
    content: [
      {
        widgetName: 'raTextBlock',
        text: { items: [{ type: 'text', content: 'Электронная инструкция на русском языке доступна по QR-коду' }] },
      },
      {
        widgetName: 'raShowcase',
        type: 'tileXL',
        blocks: imgs.map((src) => ({ img: { src, srcMobile: src }, imgLink: '' })),
      },
    ],
    version: 0.3,
  };
  assert.deepEqual(auditRichContentText(JSON.stringify(rc)), { externalLinks: 0, foreignImages: 0 });
  const { value, report } = sanitizeRichJson(rc);
  assert.equal(report.removedMedia, 0);
  assert.equal(report.removedBlocks, 0);
  assert.equal(value.content[1].blocks.length, 3);
  assert.equal((JSON.stringify(value).match(/ir-20\.ozonstatic\.cn/g) || []).length, 6);
});

test('ir-* 系列 Ozon 中国区 CDN 子域全部识别为自有域名', () => {
  for (const host of [
    'ir-1.ozonstatic.cn',
    'ir-20.ozonstatic.cn',
    'ir-21.ozonstatic.cn',
    'cdn1.ozone.ru',
    'ir.ozonstatic.com',
  ]) {
    assert.equal(isOzonMediaUrl(`https://${host}/s3/a.jpg`), true, `${host} 应识别为 Ozon 自有`);
  }
  assert.equal(isOzonMediaUrl('https://ir-20.ozonstatic.cn.evil.com/a.jpg'), false);
});

test('Ozon 站内链接不再被误报为站外链接', () => {
  const audit = auditRichContentText(
    JSON.stringify({ content: [{ imgLink: 'https://www.ozon.ru/product/123456/' }] })
  );
  assert.equal(audit.externalLinks, 0);
});
