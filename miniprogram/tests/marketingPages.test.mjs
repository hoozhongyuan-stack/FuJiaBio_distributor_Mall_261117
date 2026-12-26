/**
 * 营销展示行为断言（M5-02，node --test）：纯逻辑 + 页面处理器。
 *
 * `utils/marketing.ts` 直接转译执行；页面用 `utils/api` / `utils/request` 桩捕获请求与渲染数据，
 * 验证 `/home-layout` 与 `/pages/{slug}` 的降级、sanitize 与跳转行为。
 */

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath, pathToFileURL } from 'node:url'
import ts from 'typescript'

const baseRequire = createRequire(import.meta.url)
const ROOT = fileURLToPath(new URL('../', import.meta.url))

function relKey(filePath) {
  return filePath.slice(ROOT.length).replace(/\\/g, '/').replace(/\.ts$/, '')
}

function loadTsModule(filePath, stubs = {}) {
  const key = relKey(filePath)
  if (Object.prototype.hasOwnProperty.call(stubs, key)) return stubs[key]
  const source = readFileSync(filePath, 'utf8')
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 },
  })
  const module = { exports: {} }
  const requireFn = (specifier) => {
    if (!specifier.startsWith('.')) return baseRequire(specifier)
    const withExt = specifier.endsWith('.ts') ? specifier : `${specifier}.ts`
    const resolved = fileURLToPath(new URL(withExt, pathToFileURL(filePath)))
    return loadTsModule(resolved, stubs)
  }
  new Function('exports', 'require', 'module', outputText)(module.exports, requireFn, module)
  return module.exports
}

const marketing = loadTsModule(path.join(ROOT, 'utils/marketing.ts'))

function createPage(config) {
  const page = {}
  Object.keys(config).forEach((key) => {
    page[key] = config[key]
  })
  page.data = structuredClone(config.data)
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }
  return page
}

const wxState = { navigate: [], switchTab: [], reLaunch: [], clipboard: [], toast: [], stopPullDown: 0 }
globalThis.wx = {
  navigateTo: (options) => wxState.navigate.push(options),
  switchTab: (options) => wxState.switchTab.push(options),
  reLaunch: (options) => wxState.reLaunch.push(options),
  setClipboardData: (options) => wxState.clipboard.push(options),
  showToast: (options) => wxState.toast.push(options),
  stopPullDownRefresh: () => {
    wxState.stopPullDown += 1
  },
  request: () => {
    throw new Error('页面不得直接调用 wx.request')
  },
}

function loadPage(relPath, api, session = { hasToken: () => true }) {
  const requestStub = {
    describeError: (error) => ({ message: error.message ?? String(error), request_id: 'req-1' }),
    isApiError: (error) => Boolean(error && typeof error.status === 'number'),
  }
  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, relPath), {
    'utils/api': api,
    'utils/request': requestStub,
    'utils/session': session,
  })
  assert.notEqual(captured, null, `${relPath} 未调用 Page()`)
  return createPage(captured)
}

function makeSlot(overrides = {}) {
  return {
    id: 1,
    title: 'Banner A',
    image_file_id: 11,
    link_type: 'page',
    link_ref: 'member-day',
    sort_no: 1,
    status: 'enabled',
    ...overrides,
  }
}

test('营销纯逻辑：纯文本去标签/控制字符/截断', () => {
  assert.equal(marketing.plainText('<script>alert(1)</script>早安'), 'alert(1)早安')
  assert.equal(marketing.plainText('<b>加粗</b>\n第二行\u0001'), '加粗\n第二行')
  assert.equal(marketing.plainText('abcdef', 3), 'abc')
  assert.equal(marketing.plainText(123), '')
})

test('营销纯逻辑：链接解析仅允许 http(s) 外链与微页面路径', () => {
  const page = marketing.resolveMarketingLink('page', 'member day')
  assert.equal(page.kind, 'page')
  assert.equal(page.path, '/pages/marketing/page/index?slug=member%20day')
  const url = marketing.resolveMarketingLink('url', 'https://example.com/a')
  assert.equal(url.kind, 'url')
  assert.equal(url.url, 'https://example.com/a')
  assert.equal(marketing.resolveMarketingLink('url', 'javascript:alert(1)').kind, 'none')
  assert.equal(marketing.resolveMarketingLink('url', 'ftp://x').kind, 'none')
  assert.equal(marketing.resolveMarketingLink('product', '88').kind, 'product')
  assert.equal(marketing.resolveMarketingLink('page', '  ').kind, 'none')
})

test('营销纯逻辑：首页视图过滤非 enabled 并映射链接', () => {
  const view = marketing.buildHomeView({
    banners: [makeSlot(), makeSlot({ id: 2, status: 'disabled' })],
    nav_items: [makeSlot({ id: 3, link_type: 'url', link_ref: 'https://example.com/n' })],
    popup_ads: [makeSlot({ id: 4, link_type: 'none', link_ref: '' })],
    pages: [{ slug: 'member-day', title: '会员日' }, { slug: '', title: '脏数据' }],
  })
  assert.equal(view.banners.length, 1)
  assert.equal(view.banners[0].link.kind, 'page')
  assert.equal(view.navItems[0].link.kind, 'url')
  assert.equal(view.popupAds[0].link.kind, 'none')
  assert.deepEqual(view.pages, [{ slug: 'member-day', title: '会员日' }])
})

test('营销纯逻辑：微页面渲染块排序、sanitize 与图片去重', () => {
  const blocks = marketing.buildRenderBlocks([
    {
      component_type: 'rich_text',
      sort_no: 3,
      title: '<i>富文本</i>',
      config: { text: '<b>加粗</b>\n第二行', raw: 'drop' },
      ref_ids: [],
    },
    {
      component_type: 'image',
      sort_no: 2,
      title: '主图',
      config: { file_id: 21, alt: '<script>x</script>说明' },
      ref_ids: [21, 22],
    },
    {
      component_type: 'product_grid',
      sort_no: 1,
      title: '商品',
      config: { columns: 9 },
      ref_ids: [5],
    },
    {
      component_type: 'banner',
      sort_no: 4,
      title: '横幅',
      config: { file_id: 30, link_type: 'page', link_ref: 'p1' },
      ref_ids: [],
    },
  ])
  assert.deepEqual(blocks.map((block) => block.component_type), [
    'product_grid',
    'image',
    'rich_text',
    'banner',
  ])
  assert.equal(blocks[0].columns, 2, 'columns 超出 1..6 兜底为 2 列（手机窄屏降级）')
  assert.deepEqual(blocks[0].product_ids, [5], 'product_grid 保留 ref_ids 供 /products?ids= 批量解析')
  assert.deepEqual(blocks[0].products, [])
  assert.deepEqual([...blocks[1].image_file_ids], [21, 22])
  assert.equal(blocks[1].text, 'x说明')
  assert.equal(blocks[2].text, '加粗\n第二行')
  assert.equal(blocks[2].title, '富文本')
  assert.deepEqual([...blocks[3].image_file_ids], [30])
  assert.equal(blocks[3].link.kind, 'page')
})

test('营销纯逻辑：图片路径批量加载失败降级为空串', async () => {
  const items = await marketing.hydrateImages(
    [
      { id: 1, image_file_id: 11 },
      { id: 2, image_file_id: null },
      { id: 3, image_file_id: 13 },
    ],
    async (fileId) => {
      if (fileId === 13) throw new Error('download failed')
      return `wxfile://tmp/${fileId}.png`
    },
  )
  assert.deepEqual(items.map((item) => item.image_path), [
    'wxfile://tmp/11.png',
    '',
    '',
  ])
  const blocks = await marketing.hydrateBlockImages(
    [
      {
        key: 'image-1',
        component_type: 'image',
        sort_no: 1,
        title: '',
        text: '',
        image_file_ids: [21, 22],
        columns: null,
        link: marketing.resolveMarketingLink('none', ''),
      },
    ],
    async (fileId) => `wxfile://tmp/${fileId}.png`,
  )
  assert.deepEqual(blocks[0].image_paths, ['wxfile://tmp/21.png', 'wxfile://tmp/22.png'])
})

test('营销首页页面：加载布局、过滤停用、图片本地化与跳转', async () => {
  const page = loadPage('pages/marketing/home/index.ts', {
    fetchHomeLayout: async () => ({
      banners: [
        makeSlot(),
        makeSlot({ id: 2, status: 'disabled', title: '停用项' }),
        makeSlot({ id: 3, title: '外链', link_type: 'url', link_ref: 'https://example.com/x', image_file_id: null }),
      ],
      nav_items: [makeSlot({ id: 4, title: '导航', image_file_id: 14 })],
      popup_ads: [makeSlot({ id: 5, title: '弹窗', link_type: 'none', link_ref: '' })],
      pages: [{ slug: 'member-day', title: '会员日' }],
    }),
    downloadPublicImage: async (fileId) => `wxfile://tmp/${fileId}.png`,
  })
  await page.load()
  assert.equal(page.data.loading, false)
  assert.equal(page.data.degraded, false)
  assert.deepEqual(page.data.banners.map((item) => item.id), [1, 3])
  assert.equal(page.data.banners[0].image_path, 'wxfile://tmp/11.png')
  assert.equal(page.data.navItems.length, 1)
  assert.equal(page.data.popupAds.length, 1)
  assert.deepEqual(page.data.pages, [{ slug: 'member-day', title: '会员日' }])

  wxState.navigate.length = 0
  wxState.clipboard.length = 0
  page.onSlotTap({ currentTarget: { dataset: { scope: 'banners', index: 0 } } })
  assert.equal(wxState.navigate[0].url, '/pages/marketing/page/index?slug=member-day')
  page.onSlotTap({ currentTarget: { dataset: { scope: 'banners', index: 1 } } })
  assert.equal(wxState.clipboard[0].data, 'https://example.com/x')
  page.onPageTap({ currentTarget: { dataset: { slug: 'member-day' } } })
  assert.equal(wxState.navigate[1].url, '/pages/marketing/page/index?slug=member-day')
})

test('营销首页页面：接口失败降级默认页（清空布局但保留错误提示）', async () => {
  const page = loadPage('pages/marketing/home/index.ts', {
    fetchHomeLayout: async () => {
      const error = new Error('网络异常')
      error.status = 500
      throw error
    },
    downloadPublicImage: async () => '',
  })
  await page.load()
  assert.equal(page.data.degraded, true)
  assert.deepEqual(page.data.banners, [])
  assert.deepEqual(page.data.navItems, [])
  assert.deepEqual(page.data.pages, [])
  assert.equal(page.data.errorMessage, '网络异常')
})

test('营销首页游客态：无 token 零请求 /home-layout 与 GET /files，展示登录出口', async () => {
  let layoutCalls = 0
  let imageCalls = 0
  const page = loadPage(
    'pages/marketing/home/index.ts',
    {
      fetchHomeLayout: async () => {
        layoutCalls += 1
        return { banners: [makeSlot()], nav_items: [], popup_ads: [], pages: [] }
      },
      downloadPublicImage: async () => {
        imageCalls += 1
        return 'should-not-download'
      },
    },
    { hasToken: () => false },
  )
  await page.load()
  assert.equal(layoutCalls, 0, '无 token 不得请求需客户会话的 /home-layout')
  assert.equal(imageCalls, 0, '游客态不得请求 GET /files')
  assert.equal(page.data.guest, true)
  assert.equal(page.data.loading, false)
  assert.equal(page.data.degraded, false)
  assert.equal(page.data.skeletonState, 'done')
  assert.deepEqual(page.data.banners, [])
  assert.deepEqual(page.data.pages, [])

  wxState.switchTab.length = 0
  page.goLogin()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/index/index')
  page.goCategory()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/category/index')
  const wxml = readFileSync(path.join(ROOT, 'pages/marketing/home/index.wxml'), 'utf8')
  const wxss = readFileSync(path.join(ROOT, 'pages/marketing/home/index.wxss'), 'utf8')
  assert.ok(wxml.includes('class="empty__action" bindtap="goLogin"'))
  assert.ok(wxml.includes('class="placeholder__link" bindtap="goCategory"'))
  assert.ok(wxml.includes('登录后查看活动内容'))
  assert.ok(wxss.includes('.placeholder__link {'), '游客文字链样式必须在 home 页本地定义')
  assert.ok(wxss.includes('var(--color-text-link)'))
})

test('微页面游客态：无 token 零请求 /pages/{slug} 与 GET /files，保留登录与返回出口', async () => {
  let pageCalls = 0
  let imageCalls = 0
  const page = loadPage(
    'pages/marketing/page/index.ts',
    {
      fetchPublishedPage: async () => {
        pageCalls += 1
        return { page_id: 1, slug: 'member-day', title: '会员日', version_id: 1, version_no: 1, published_at: null, components: [] }
      },
      downloadPublicImage: async () => {
        imageCalls += 1
        return 'should-not-download'
      },
    },
    { hasToken: () => false },
  )
  page.onLoad({ slug: 'member-day' })
  await new Promise((resolve) => setTimeout(resolve, 0))
  assert.equal(pageCalls, 0, '无 token 不得请求需客户会话的 /pages/{slug}')
  assert.equal(imageCalls, 0, '游客态不得请求 GET /files')
  assert.equal(page.data.guest, true)
  assert.equal(page.data.loading, false)
  assert.equal(page.data.degraded, false)
  assert.equal(page.data.skeletonState, 'done')
  assert.equal(page.data.slug, 'member-day')
  assert.deepEqual(page.data.blocks, [])

  wxState.switchTab.length = 0
  wxState.reLaunch.length = 0
  page.goLogin()
  assert.equal(wxState.switchTab.at(-1).url, '/pages/index/index')
  page.goHome()
  assert.equal(wxState.reLaunch.at(-1).url, '/pages/marketing/home/index')
  const wxml = readFileSync(path.join(ROOT, 'pages/marketing/page/index.wxml'), 'utf8')
  assert.ok(wxml.includes('bindtap="goLogin"'))
  assert.ok(wxml.includes('bindtap="goHome"'))
  assert.ok(wxml.includes('登录后查看活动内容'))
})

test('微页面：仅渲染服务端清洗后的组件，图片本地化；404 降级默认页', async () => {
  const page = loadPage('pages/marketing/page/index.ts', {
    fetchPublishedPage: async (slug) => {
      assert.equal(slug, 'member-day')
      return {
        page_id: 9,
        slug: 'member-day',
        title: '会员日',
        version_id: 31,
        version_no: 2,
        published_at: '2026-12-21T00:00:00Z',
        components: [
          { component_type: 'notice', sort_no: 1, title: '公告', config: { text: '早安' }, ref_ids: [] },
          { component_type: 'image', sort_no: 2, title: '主图', config: { file_id: 21 }, ref_ids: [21] },
          { component_type: 'rich_text', sort_no: 3, title: '说明', config: { text: '<b>加粗</b>' }, ref_ids: [] },
        ],
      }
    },
    downloadPublicImage: async (fileId) => `wxfile://tmp/${fileId}.png`,
  })
  page.onLoad({ slug: 'member-day' })
  await new Promise((resolve) => setTimeout(resolve, 0))
  assert.equal(page.data.degraded, false)
  assert.equal(page.data.title, '会员日')
  assert.equal(page.data.versionNo, 2)
  assert.equal(page.data.blocks.length, 3)
  assert.equal(page.data.blocks[0].text, '早安')
  assert.deepEqual(page.data.blocks[1].image_paths, ['wxfile://tmp/21.png'])
  assert.equal(page.data.blocks[2].text, '加粗')

  const missing = loadPage('pages/marketing/page/index.ts', {
    fetchPublishedPage: async () => {
      const error = new Error('资源不存在')
      error.status = 404
      throw error
    },
    downloadPublicImage: async () => '',
  })
  missing.onLoad({ slug: 'offline-page' })
  await new Promise((resolve) => setTimeout(resolve, 0))
  assert.equal(missing.data.degraded, true)
  assert.deepEqual(missing.data.blocks, [])
  assert.equal(missing.data.errorMessage, '页面已下线或不存在')

  const empty = loadPage('pages/marketing/page/index.ts', {
    fetchPublishedPage: async () => {
      throw new Error('不应调用')
    },
    downloadPublicImage: async () => '',
  })
  empty.onLoad({})
  assert.equal(empty.data.degraded, true)
  assert.equal(empty.data.errorMessage, '缺少页面标识')
})
