/**
 * 售后页面处理器行为断言（node --test，无额外依赖）。
 *
 * 把页面与 `utils/*.ts` 用 TypeScript 编译器转成 CommonJS 后直接执行：
 * - `utils/api` 注入可替换桩，验证页面发出的请求参数、幂等键与错误分支；
 * - `utils/request` 用真实实现（仅桩 `utils/session` 与全局 `wx`），保证 `ApiError` /
 *   `isApiError` / `isSessionTerminated` / `newIdempotencyKey` 与线上同口径；
 * - 全局 `Page()` 捕获配置对象，`setData` 落到实例 `data`，真正调用页面处理器。
 */

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import test, { beforeEach } from 'node:test'
import { fileURLToPath, pathToFileURL } from 'node:url'
import ts from 'typescript'

const baseRequire = createRequire(import.meta.url)
const ROOT = fileURLToPath(new URL('../', import.meta.url))

// ---------- 转译加载器 ----------

function relKey(filePath) {
  return filePath.slice(ROOT.length).replace(/\\/g, '/').replace(/\.ts$/, '')
}

function loadTsModule(filePath, stubs = {}) {
  const key = relKey(filePath)
  if (Object.prototype.hasOwnProperty.call(stubs, key)) return stubs[key]
  const source = readFileSync(filePath, 'utf8')
  const { outputText } = ts.transpileModule(source, {
    compilerOptions: {
      module: ts.ModuleKind.CommonJS,
      target: ts.ScriptTarget.ES2020,
    },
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

function createSessionStub() {
  const state = { cleared: 0, token: 'token-1', acting: null }
  const stub = {
    clearToken: () => {
      state.cleared += 1
    },
    getToken: () => state.token,
    setToken: (token) => {
      state.token = token
    },
    getActingCustomerId: () => state.acting,
    setActingCustomerId: (id) => {
      state.acting = id
    },
    hasToken: () => state.token !== '',
    clearActingScope: () => {
      state.acting = null
    },
    getActingCustomerProfile: () => null,
    setActingCustomerProfile: () => {},
  }
  return { stub, state }
}

function createApiStub() {
  const notStubbed = (name) => async () => {
    throw new Error(`api.${name} 未设置桩`)
  }
  return {
    fetchOrder: notStubbed('fetchOrder'),
    fetchMyAfterSales: async () => ({ items: [], page: { page: 1, page_size: 10, total: 0 } }),
    createAfterSale: notStubbed('createAfterSale'),
    uploadProofFile: notStubbed('uploadProofFile'),
    fetchAfterSale: notStubbed('fetchAfterSale'),
    withdrawAfterSale: notStubbed('withdrawAfterSale'),
    fetchRefund: notStubbed('fetchRefund'),
    fetchMe: notStubbed('fetchMe'),
    miniLogin: notStubbed('miniLogin'),
    cancelOrder: notStubbed('cancelOrder'),
    createPayment: notStubbed('createPayment'),
    downloadProofFile: notStubbed('downloadProofFile'),
  }
}

function loadPageConfig(relPath, overrides = {}) {
  const session = createSessionStub()
  const requestModule = loadTsModule(path.join(ROOT, 'utils/request.ts'), {
    'utils/session': session.stub,
  })
  const apiStub = { ...createApiStub(), ...overrides.api }
  const stubs = {
    'utils/api': apiStub,
    'utils/request': requestModule,
    'utils/session': session.stub,
  }
  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, relPath), stubs)
  assert.notEqual(captured, null, `${relPath} 未调用 Page()`)
  return { config: captured, apiStub, requestModule, sessionState: session.state }
}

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

// ---------- 全局 wx / getApp 桩 ----------

const wxCalls = {
  toast: [],
  modal: [],
  navigateTo: [],
  redirectTo: [],
  reLaunch: [],
  clipboard: [],
  stopPullDownRefresh: 0,
  modalConfirm: true,
  files: new Map(),
  download: [],
  openDocument: [],
  previewImage: [],
  downloadStatus: 200,
  downloadTempPath: 'wxfile://tmp/proof-77.pdf',
  downloadFail: false,
}

globalThis.wx = {
  showToast: (options) => wxCalls.toast.push(options),
  showModal: (options) => {
    wxCalls.modal.push(options)
    if (wxCalls.modalConfirm && typeof options.success === 'function') {
      options.success({ confirm: true, cancel: false, content: '' })
    }
  },
  navigateTo: (options) => wxCalls.navigateTo.push(options),
  redirectTo: (options) => wxCalls.redirectTo.push(options),
  reLaunch: (options) => wxCalls.reLaunch.push(options),
  setClipboardData: (options) => wxCalls.clipboard.push(options),
  stopPullDownRefresh: () => {
    wxCalls.stopPullDownRefresh += 1
  },
  request: () => {
    throw new Error('页面不得直接调用 wx.request')
  },
  chooseImage: () => {
    throw new Error('测试未准备 chooseImage 桩')
  },
  getFileSystemManager: () => ({
    readFileSync: (filePath) => {
      if (!wxCalls.files.has(filePath)) throw new Error(`测试文件不存在：${filePath}`)
      return wxCalls.files.get(filePath)
    },
  }),
  downloadFile: (options) => {
    wxCalls.download.push(options)
    if (wxCalls.downloadFail) {
      if (typeof options.fail === 'function') options.fail({ errMsg: 'downloadFile:fail' })
      return
    }
    if (typeof options.success === 'function') {
      options.success({ statusCode: wxCalls.downloadStatus, tempFilePath: wxCalls.downloadTempPath })
    }
  },
  openDocument: (options) => {
    wxCalls.openDocument.push(options)
  },
  previewImage: (options) => {
    wxCalls.previewImage.push(options)
  },
}

globalThis.getApp = () => ({ globalData: { baseUrl: '' } })

beforeEach(() => {
  wxCalls.toast = []
  wxCalls.modal = []
  wxCalls.navigateTo = []
  wxCalls.redirectTo = []
  wxCalls.reLaunch = []
  wxCalls.clipboard = []
  wxCalls.stopPullDownRefresh = 0
  wxCalls.modalConfirm = true
  wxCalls.files = new Map()
  wxCalls.download = []
  wxCalls.openDocument = []
  wxCalls.previewImage = []
  wxCalls.downloadStatus = 200
  wxCalls.downloadTempPath = 'wxfile://tmp/proof-77.pdf'
  wxCalls.downloadFail = false
})

// ---------- 通用夹具 ----------

function deferred() {
  let resolve
  let reject
  const promise = new Promise((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function flush() {
  return new Promise((resolve) => setTimeout(resolve, 0))
}

function makeItem(overrides = {}) {
  return {
    order_item_id: 11,
    product_name: '测试商品',
    spec_text: '500ml×12',
    unit_name: '箱',
    factor_to_base: 12,
    qty: 2,
    refund_cent: 1000,
    received_qty: 0,
    restock_qty: 0,
    damage_qty: 0,
    commission_reversal_cent: 0,
    restock_unit_cost: null,
    restock_value: null,
    ...overrides,
  }
}

function makeAfterSale(overrides = {}) {
  return {
    after_sale_no: 'AS202612210001',
    order_no: 'SO-1',
    customer_id: 1,
    company_name: '测试客户',
    kind: 'return_refund',
    status: 'pending_review',
    initiated_by: 'customer',
    initiator_id: 1,
    initiated_channel: 'miniprogram',
    is_complaint: false,
    description: '',
    reason: '破损',
    reject_reason: null,
    reviewed_by: null,
    reviewed_at: null,
    warehouse_id: null,
    received_by: null,
    received_at: null,
    received_mismatch: false,
    received_remark: '',
    invoice_check_required: false,
    refund: null,
    proof_file_ids: [],
    items: [makeItem()],
    created_at: '2026-12-21T02:00:00Z',
    cancelled_at: null,
    closed_at: null,
    ...overrides,
  }
}

function makeLine(overrides = {}) {
  return {
    order_item_id: 11,
    product_name: '测试商品',
    spec_text: '500ml×12',
    unit_name: '箱',
    factor_to_base: 12,
    qty: 5,
    unit_price_cent: 1200,
    price_source: 'base',
    line_amount_cent: 6000,
    discount_share_cent: 0,
    net_amount_cent: 6000,
    delivery_fee_cent: 0,
    returned_qty: 1,
    refunded_cent: 500,
    qty_received: 5,
    ...overrides,
  }
}

function makeOrder(overrides = {}) {
  return {
    order_no: 'SO-1',
    status: 'completed',
    customer_status: 'completed',
    channel: 'self',
    payment_method: 'online',
    warehouse_id: 1,
    goods_amount_cent: 6000,
    discount_cent: 0,
    payable_cent: 6000,
    paid_cent: 6000,
    refunded_cent: 0,
    recovery_cent: 0,
    items: [makeLine()],
    coupons: [],
    receiver: { name: '张三', phone: '13800000000', address: '测试地址' },
    expected_slot: null,
    pay_deadline_at: null,
    timeline: [],
    delivery: {
      task_no: 'PS1',
      task_status: 'completed',
      courier_name: '李四',
      courier_phone: '13900000000',
      signed_at: '2026-12-21T02:00:00Z',
      can_force_transfer: false,
    },
    documents: {
      note_no: null,
      version_no: null,
      print_status: null,
      receipt_status: null,
      collection_status: null,
    },
    after_sale_deadline_at: '2099-01-01T00:00:00Z',
    ...overrides,
  }
}

function makeRow(overrides = {}) {
  return {
    order_item_id: 11,
    product_name: '测试商品',
    spec_text: '500ml×12',
    unit_name: '箱',
    qty: 5,
    returned_qty: 1,
    net_text: '60.00',
    available_qty: 4,
    available_amount_text: '55.00',
    qty_input: '1',
    refund_input: '10',
    row_error: '',
    qty_error: '',
    refund_error: '',
    ...overrides,
  }
}

function setupCreateForSubmit(page, overrides = {}) {
  page.setData({
    orderNo: 'SO-1',
    loading: false,
    loadError: '',
    requestId: '',
    errorMessage: '',
    fieldErrors: [],
    canApply: true,
    entryHint: '',
    lines: [makeLine()],
    occupied: {},
    rows: [makeRow()],
    kind: 'refund_only',
    reason: '破损',
    reasonError: '',
    description: '',
    descriptionError: '',
    itemsError: '',
    proofError: '',
    proofs: [],
    pendingProofs: [],
    uploading: false,
    submitting: false,
    submitKey: '',
    ...overrides,
  })
}

const CREATE_PAGE = 'packages/aftersale/pages/create/index.ts'
const DETAIL_PAGE = 'packages/aftersale/pages/detail/index.ts'
const HOME_PAGE = 'packages/aftersale/pages/home/index.ts'
const INDEX_PAGE = 'pages/index/index.ts'
const PROFILE_PAGE = 'pages/profile/index.ts'
const ORDER_DETAIL_PAGE = 'pages/order/detail/index.ts'

// ---------- create 页：onSubmit 错误分支 ----------

test('create onSubmit：403 AFTER_SALE_WINDOW_EXPIRED 只 setData 提示，不清令牌、不 reLaunch、不换页', async () => {
  const env = loadPageConfig(CREATE_PAGE)
  const page = createPage(env.config)
  setupCreateForSubmit(page)
  let calls = 0
  env.apiStub.createAfterSale = async () => {
    calls += 1
    throw new env.requestModule.ApiError({
      status: 403,
      code: 'AFTER_SALE_WINDOW_EXPIRED',
      message: '已超过售后时限',
      request_id: 'req-403',
    })
  }

  await page.onSubmit()

  assert.equal(calls, 1)
  assert.equal(page.data.submitting, false)
  assert.equal(page.data.errorMessage, '已超过售后时限')
  assert.equal(page.data.requestId, 'req-403')
  assert.equal(page.data.submitKey, '')
  assert.equal(env.sessionState.cleared, 0)
  assert.equal(wxCalls.reLaunch.length, 0)
  assert.equal(wxCalls.redirectTo.length, 0)
  assert.equal(wxCalls.toast.length, 0)
})

test('create onSubmit：409 读顶层 current_status / allowed_actions，提示后重新加载', async () => {
  const env = loadPageConfig(CREATE_PAGE)
  const page = createPage(env.config)
  setupCreateForSubmit(page)
  let loadCalls = 0
  env.apiStub.fetchOrder = async (orderNo) => {
    assert.equal(orderNo, 'SO-1')
    loadCalls += 1
    return makeOrder()
  }
  env.apiStub.fetchMyAfterSales = async () => ({
    items: [],
    page: { page: 1, page_size: 100, total: 0 },
  })
  env.apiStub.createAfterSale = async () => {
    throw new env.requestModule.ApiError({
      status: 409,
      code: 'STATE_CONFLICT',
      message: '状态已变更',
      request_id: 'req-409',
      current_status: 'completed',
      allowed_actions: ['initiate_refund'],
    })
  }

  await page.onSubmit()

  assert.equal(page.data.submitting, false)
  assert.equal(page.data.submitKey, '')
  assert.match(page.data.errorMessage, /已完成/)
  assert.match(page.data.errorMessage, /可执行：发起退款/)
  assert.equal(wxCalls.toast.length, 1)
  assert.match(wxCalls.toast[0].title, /已完成/)
  assert.match(wxCalls.toast[0].title, /可执行：发起退款/)

  await flush()
  assert.equal(loadCalls, 1)
  assert.equal(page.data.loading, false)
  assert.equal(page.data.rows.length, 1)
})

test('create onSubmit：422 按 details[].field 落到对应行（qty / refund_cent / reason）', async () => {
  const env = loadPageConfig(CREATE_PAGE)
  const page = createPage(env.config)
  setupCreateForSubmit(page)
  env.apiStub.createAfterSale = async () => {
    throw new env.requestModule.ApiError({
      status: 422,
      code: 'VALIDATION_FAILED',
      message: '参数校验失败',
      request_id: 'req-422',
      details: [
        { field: 'items[0].qty', reason: '数量超过可申请上限' },
        { field: 'items[0].refund_cent', reason: '金额超过可退上限' },
        { field: 'reason', reason: '原因不合规' },
      ],
    })
  }

  await page.onSubmit()

  assert.equal(page.data.submitting, false)
  assert.equal(page.data.submitKey, '')
  assert.equal(page.data.rows[0].qty_error, '数量超过可申请上限')
  assert.equal(page.data.rows[0].refund_error, '金额超过可退上限')
  assert.equal(page.data.reasonError, '原因不合规')
  assert.equal(page.data.errorMessage, '数量超过可申请上限')
})

test('create onSubmit：重复点击（submitting=true）只发一次请求，成功后 redirectTo 详情', async () => {
  const env = loadPageConfig(CREATE_PAGE)
  const page = createPage(env.config)
  setupCreateForSubmit(page)
  const pending = deferred()
  let calls = 0
  env.apiStub.createAfterSale = async () => {
    calls += 1
    return pending.promise
  }

  const first = page.onSubmit()
  const second = page.onSubmit()
  assert.equal(calls, 1)
  assert.equal(page.data.submitting, true)

  pending.resolve({ after_sale_no: 'AS 9' })
  await Promise.all([first, second])

  assert.equal(calls, 1)
  assert.equal(page.data.submitting, false)
  assert.equal(page.data.submitKey, '')
  assert.equal(wxCalls.toast[0].title, '售后已提交')
  assert.deepEqual(wxCalls.redirectTo, [
    { url: '/packages/aftersale/pages/detail/index?after_sale_no=AS%209' },
  ])
})

test('create onSubmit：网络/5xx 重试复用同一把 Idempotency-Key，403 后换键', async () => {
  const env = loadPageConfig(CREATE_PAGE)
  const page = createPage(env.config)
  setupCreateForSubmit(page)
  const keys = []
  let mode = 'network'
  env.apiStub.createAfterSale = async (_orderNo, _payload, key) => {
    keys.push(key)
    if (mode === 'network') {
      throw new env.requestModule.ApiError({
        status: 0,
        code: 'NETWORK_ERROR',
        message: '网络异常，请稍后重试',
        request_id: '',
      })
    }
    if (mode === '503') {
      throw new env.requestModule.ApiError({
        status: 503,
        code: 'SERVICE_UNAVAILABLE',
        message: '服务暂时不可用',
        request_id: 'req-503',
      })
    }
    throw new env.requestModule.ApiError({
      status: 403,
      code: 'AFTER_SALE_WINDOW_EXPIRED',
      message: '已超过售后时限',
      request_id: 'req-403',
    })
  }

  await page.onSubmit()
  const firstKey = keys[0]
  assert.equal(page.data.submitKey, firstKey)

  mode = '503'
  await page.onSubmit()
  assert.equal(keys[1], firstKey)
  assert.equal(page.data.submitKey, firstKey)

  mode = '403'
  await page.onSubmit()
  assert.equal(keys[2], firstKey)
  assert.equal(page.data.submitKey, '')

  mode = 'network'
  await page.onSubmit()
  assert.notEqual(keys[3], firstKey)
  assert.equal(page.data.submitKey, keys[3])
})

test('create onSubmit：403 / 409 / 422 失败后都换新键，不复用旧键', async () => {
  for (const status of [403, 409, 422]) {
    const env = loadPageConfig(CREATE_PAGE)
    const page = createPage(env.config)
    setupCreateForSubmit(page)
    env.apiStub.fetchOrder = async () => makeOrder()
    env.apiStub.fetchMyAfterSales = async () => ({
      items: [],
      page: { page: 1, page_size: 100, total: 0 },
    })
    const keys = []
    env.apiStub.createAfterSale = async (_orderNo, _payload, key) => {
      keys.push(key)
      throw new env.requestModule.ApiError({
        status,
        code: 'ERR',
        message: '失败',
        request_id: `req-${status}`,
        current_status: status === 409 ? 'completed' : undefined,
        allowed_actions: status === 409 ? ['initiate_refund'] : undefined,
        details: status === 422 ? [] : undefined,
      })
    }

    await page.onSubmit()
    assert.equal(page.data.submitKey, '', `status ${status} 失败后应清键`)
    await page.onSubmit()
    assert.equal(keys.length, 2)
    assert.notEqual(keys[1], keys[0], `status ${status} 重试应换新键`)
    await flush()
  }
})

// ---------- create 页：占用拉取与举证上传 ----------

test('create load：按 order_no 过滤并按 total 翻页拉全，占用跨页汇总', async () => {
  const env = loadPageConfig(CREATE_PAGE)
  const page = createPage(env.config)
  const queries = []
  env.apiStub.fetchOrder = async (orderNo) => {
    assert.equal(orderNo, 'SO-1')
    return makeOrder()
  }
  env.apiStub.fetchMyAfterSales = async (query) => {
    queries.push(query)
    if (query.page === 1) {
      return {
        items: [makeAfterSale({ status: 'approved', items: [makeItem({ qty: 2, refund_cent: 1000 })] })],
        page: { page: 1, page_size: 100, total: 2 },
      }
    }
    return {
      items: [
        makeAfterSale({
          after_sale_no: 'AS2',
          status: 'awaiting_goods',
          items: [makeItem({ qty: 1, refund_cent: 500 })],
        }),
      ],
      page: { page: 2, page_size: 100, total: 2 },
    }
  }

  page.setData({ orderNo: 'SO-1' })
  await page.load()

  assert.equal(queries.length, 2)
  assert.deepEqual(
    queries.map((query) => [query.order_no, query.page, query.page_size]),
    [
      ['SO-1', 1, 100],
      ['SO-1', 2, 100],
    ],
  )
  assert.deepEqual(page.data.occupied[11], { qty: 3, refund_cent: 1500 })
  assert.equal(page.data.rows[0].available_qty, 1)
  assert.equal(page.data.rows[0].available_amount_text, '40.00')
  assert.equal(page.data.canApply, true)
})

test('create 举证上传：每张图各自一把幂等键，失败重试复用同一把键', async () => {
  const env = loadPageConfig(CREATE_PAGE)
  const page = createPage(env.config)
  wxCalls.files.set('/tmp/a.jpg', new Uint8Array([0xff, 0xd8, 0xff, 0xe0]).buffer)
  const calls = []
  let attempt = 0
  env.apiStub.uploadProofFile = async (raw, mime, key) => {
    calls.push({ raw, mime, key })
    attempt += 1
    if (attempt === 1) {
      throw new env.requestModule.ApiError({
        status: 500,
        code: 'INTERNAL',
        message: '上传失败',
        request_id: 'req-up',
      })
    }
    return { id: 9, mime, size_bytes: 4, sha256: 'x', visibility: 'private', created_by: 1 }
  }
  page.setData({ uploading: false, proofs: [], pendingProofs: [], proofError: '', errorMessage: '', requestId: '' })

  await page.uploadFiles([{ path: '/tmp/a.jpg' }])
  assert.equal(calls.length, 1)
  const firstKey = calls[0].key
  assert.equal(page.data.uploading, false)
  assert.equal(page.data.proofs.length, 0)
  assert.equal(page.data.pendingProofs.length, 1)
  assert.equal(page.data.pendingProofs[0].key, firstKey)
  assert.equal(page.data.proofError, '上传失败')

  await page.onRetryProof({ currentTarget: { dataset: { index: 0 } } })
  assert.equal(calls.length, 2)
  assert.equal(calls[1].key, firstKey)
  assert.equal(page.data.proofs.length, 1)
  assert.equal(page.data.proofs[0].file_id, 9)
  assert.equal(page.data.pendingProofs.length, 0)
  assert.equal(page.data.uploading, false)
})

test('create 举证上传：一次选多张图时每张图各生成一把不同的幂等键', async () => {
  const env = loadPageConfig(CREATE_PAGE)
  const page = createPage(env.config)
  wxCalls.files.set('/tmp/a.jpg', new Uint8Array([0xff, 0xd8, 0xff, 0xe0]).buffer)
  wxCalls.files.set(
    '/tmp/b.png',
    new Uint8Array([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).buffer,
  )
  const keys = []
  env.apiStub.uploadProofFile = async (_raw, mime, key) => {
    keys.push(key)
    return { id: keys.length, mime, size_bytes: 4, sha256: 'x', visibility: 'private', created_by: 1 }
  }
  page.setData({ uploading: false, proofs: [], pendingProofs: [], proofError: '', errorMessage: '', requestId: '' })

  await page.uploadFiles([{ path: '/tmp/a.jpg' }, { path: '/tmp/b.png' }])

  assert.equal(keys.length, 2)
  assert.notEqual(keys[0], keys[1])
  assert.equal(page.data.proofs.length, 2)
  assert.equal(page.data.pendingProofs.length, 0)
})

// ---------- detail 页 ----------

test('detail：canWithdraw 优先由 allowed_actions 驱动，缺失时回退 pending_review', async () => {
  const env = loadPageConfig(DETAIL_PAGE)
  const page = createPage(env.config)
  page.setData({ afterSaleNo: 'AS-1' })

  env.apiStub.fetchAfterSale = async () =>
    makeAfterSale({ status: 'pending_review', allowed_actions: ['review_after_sale'] })
  await page.load()
  assert.equal(page.data.canWithdraw, false)

  env.apiStub.fetchAfterSale = async () =>
    makeAfterSale({ status: 'approved', allowed_actions: ['withdraw_after_sale'] })
  await page.load()
  assert.equal(page.data.canWithdraw, true)

  env.apiStub.fetchAfterSale = async () => makeAfterSale({ status: 'pending_review' })
  await page.load()
  assert.equal(page.data.canWithdraw, true)

  env.apiStub.fetchAfterSale = async () => makeAfterSale({ status: 'approved' })
  await page.load()
  assert.equal(page.data.canWithdraw, false)
})

test('detail withdraw：重复点击只发一次请求，成功后清键并刷新按钮', async () => {
  const env = loadPageConfig(DETAIL_PAGE)
  const page = createPage(env.config)
  const pending = deferred()
  let calls = 0
  env.apiStub.withdrawAfterSale = async (_afterSaleNo, _key) => {
    calls += 1
    return pending.promise
  }
  page.setData({ afterSaleNo: 'AS-1', canWithdraw: true, detail: { after_sale_no: 'AS-1', order_no: 'SO-1' }, refund: null })

  const first = page.withdraw()
  const second = page.withdraw()
  assert.equal(calls, 1)
  assert.equal(page.data.withdrawing, true)

  pending.resolve(makeAfterSale({ status: 'cancelled', allowed_actions: [] }))
  await Promise.all([first, second])

  assert.equal(calls, 1)
  assert.equal(page.data.withdrawing, false)
  assert.equal(page.data.withdrawKey, '')
  assert.equal(page.data.canWithdraw, false)
  assert.equal(wxCalls.toast[0].title, '已撤回')
  assert.equal(env.sessionState.cleared, 0)
})

test('detail withdraw：409 读顶层 current_status / allowed_actions，提示后重载详情', async () => {
  const env = loadPageConfig(DETAIL_PAGE)
  const page = createPage(env.config)
  let reloadCalls = 0
  env.apiStub.fetchAfterSale = async () => {
    reloadCalls += 1
    return makeAfterSale({ status: 'awaiting_goods', allowed_actions: ['receive_goods'] })
  }
  env.apiStub.withdrawAfterSale = async () => {
    throw new env.requestModule.ApiError({
      status: 409,
      code: 'STATE_CONFLICT',
      message: '状态已变更',
      request_id: 'req-409',
      current_status: 'awaiting_goods',
      allowed_actions: ['receive_goods'],
    })
  }
  page.setData({ afterSaleNo: 'AS-1', canWithdraw: true, refund: null })

  await page.withdraw()

  assert.equal(page.data.withdrawing, false)
  assert.equal(page.data.withdrawKey, '')
  assert.match(page.data.errorMessage, /待寄回/)
  assert.match(page.data.errorMessage, /可执行：登记收货/)
  assert.equal(wxCalls.toast.length, 1)
  assert.match(wxCalls.toast[0].title, /待寄回/)
  assert.match(wxCalls.toast[0].title, /可执行：登记收货/)
  assert.equal(reloadCalls, 1)
  assert.equal(page.data.canWithdraw, false)
  assert.equal(page.data.loading, false)
})

test('detail withdraw：403 业务拒绝只在页面内提示并刷新，不清令牌不跳登录', async () => {
  const env = loadPageConfig(DETAIL_PAGE)
  const page = createPage(env.config)
  let reloadCalls = 0
  env.apiStub.fetchAfterSale = async () => {
    reloadCalls += 1
    return makeAfterSale({ status: 'awaiting_goods', allowed_actions: ['receive_goods'] })
  }
  env.apiStub.withdrawAfterSale = async () => {
    throw new env.requestModule.ApiError({
      status: 403,
      code: 'FORBIDDEN',
      message: '无权撤回该售后',
      request_id: 'req-403',
    })
  }
  page.setData({ afterSaleNo: 'AS-1', canWithdraw: true, refund: null })

  await page.withdraw()
  await flush()

  assert.equal(page.data.withdrawing, false)
  assert.equal(page.data.errorMessage, '无权撤回该售后')
  assert.equal(page.data.requestId, 'req-403')
  assert.equal(reloadCalls, 1)
  assert.equal(env.sessionState.cleared, 0)
  assert.equal(wxCalls.reLaunch.length, 0)
})

test('detail onWithdraw：canWithdraw=false 时不弹窗不发请求；为 true 时确认后撤回', async () => {
  const env = loadPageConfig(DETAIL_PAGE)
  const page = createPage(env.config)
  let calls = 0
  env.apiStub.withdrawAfterSale = async () => {
    calls += 1
    return makeAfterSale({ status: 'cancelled', allowed_actions: [] })
  }
  page.setData({ afterSaleNo: 'AS-1', canWithdraw: false, refund: null })

  page.onWithdraw()
  assert.equal(wxCalls.modal.length, 0)
  assert.equal(calls, 0)

  page.setData({ canWithdraw: true })
  page.onWithdraw()
  page.onWithdraw()
  await flush()
  assert.equal(wxCalls.modal.length, 1)
  assert.equal(calls, 1)
  assert.equal(page.data.canWithdraw, false)
})

// ---------- home 页 ----------

test('home：切 Tab 竞态：旧 Tab 响应晚到不覆盖新 Tab，新 Tab 响应落地且 loading 复位', async () => {
  const env = loadPageConfig(HOME_PAGE)
  const page = createPage(env.config)
  const queries = []
  const pending = []
  env.apiStub.fetchMyAfterSales = (query) => {
    queries.push(query)
    const d = deferred()
    pending.push(d)
    return d.promise
  }

  page.onLoad({})
  assert.equal(queries.length, 1)
  assert.equal(queries[0].status, undefined)
  assert.equal(page.data.loading, true)

  page.onTabTap({ currentTarget: { dataset: { index: 1 } } })
  assert.equal(queries.length, 2)
  assert.equal(queries[1].status, 'pending_review')
  assert.equal(page.data.activeIndex, 1)
  assert.equal(page.data.loading, true)

  // 新 Tab 先返回：正常落地并退出 loading
  pending[1].resolve({
    items: [makeAfterSale({ after_sale_no: 'AS-NEW', status: 'pending_review' })],
    page: { page: 1, page_size: 10, total: 1 },
  })
  await flush()
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.items[0].after_sale_no, 'AS-NEW')
  assert.equal(page.data.loading, false)
  assert.equal(page.data.states.pending_review.loaded, true)

  // 旧 Tab 晚到：不得覆盖当前 Tab，也不得改动 Tab 缓存
  pending[0].resolve({
    items: [makeAfterSale({ after_sale_no: 'AS-OLD' })],
    page: { page: 1, page_size: 10, total: 1 },
  })
  await flush()
  assert.equal(page.data.activeIndex, 1)
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.items[0].after_sale_no, 'AS-NEW')
  assert.equal(page.data.loading, false)
  assert.equal(page.data.states[''].loaded, false)
})

test('home：旧 Tab 先返回时不落地也不退出 loading，等最新 Tab 响应后正常落地', async () => {
  const env = loadPageConfig(HOME_PAGE)
  const page = createPage(env.config)
  const pending = []
  env.apiStub.fetchMyAfterSales = () => {
    const d = deferred()
    pending.push(d)
    return d.promise
  }

  page.onLoad({})
  page.onTabTap({ currentTarget: { dataset: { index: 1 } } })
  assert.equal(pending.length, 2)

  pending[0].resolve({
    items: [makeAfterSale({ after_sale_no: 'AS-OLD' })],
    page: { page: 1, page_size: 10, total: 1 },
  })
  await flush()
  assert.equal(page.data.loading, true)
  assert.equal(page.data.items.length, 0)
  assert.equal(page.data.states[''].loaded, false)

  pending[1].resolve({
    items: [makeAfterSale({ after_sale_no: 'AS-NEW', status: 'pending_review' })],
    page: { page: 1, page_size: 10, total: 1 },
  })
  await flush()
  assert.equal(page.data.loading, false)
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.items[0].after_sale_no, 'AS-NEW')
})

test('home：加载失败的 Tab loading 复位且 loaded=false，允许重试并重新拉取', async () => {
  const env = loadPageConfig(HOME_PAGE)
  const page = createPage(env.config)
  let calls = 0
  env.apiStub.fetchMyAfterSales = async () => {
    calls += 1
    if (calls === 1) {
      throw new env.requestModule.ApiError({
        status: 500,
        code: 'INTERNAL',
        message: '服务暂时不可用',
        request_id: 'req-500',
      })
    }
    return {
      items: [makeAfterSale({ after_sale_no: 'AS-1' })],
      page: { page: 1, page_size: 10, total: 1 },
    }
  }

  page.onLoad({})
  await flush()
  assert.equal(page.data.loading, false)
  assert.equal(page.data.errorMessage, '服务暂时不可用')
  assert.equal(page.data.requestId, 'req-500')
  assert.equal(page.data.states[''].loaded, false)

  page.retry()
  await flush()
  assert.equal(calls, 2)
  assert.equal(page.data.loading, false)
  assert.equal(page.data.errorMessage, '')
  assert.equal(page.data.states[''].loaded, true)
  assert.equal(page.data.items.length, 1)
})

test('home：onLoad order_no 过滤列表、onShow 保持过滤刷新、清除过滤后重新全量拉取', async () => {
  const env = loadPageConfig(HOME_PAGE)
  const page = createPage(env.config)
  const queries = []
  env.apiStub.fetchMyAfterSales = async (query) => {
    queries.push(query)
    return {
      items: [makeAfterSale({ after_sale_no: 'AS-1', order_no: 'SO-1' })],
      page: { page: 1, page_size: 10, total: 1 },
    }
  }

  page.onLoad({ order_no: 'SO%2D1' })
  await flush()
  assert.equal(queries.length, 1)
  assert.equal(queries[0].order_no, 'SO-1')
  assert.equal(page.data.orderNo, 'SO-1')
  assert.equal(page.data.items.length, 1)

  // 从详情/创建返回：onShow 刷新当前 Tab，仍带 order_no
  page.onShow()
  await flush()
  assert.equal(queries.length, 2)
  assert.equal(queries[1].order_no, 'SO-1')

  page.clearOrderFilter()
  await flush()
  assert.equal(queries.length, 3)
  assert.equal(queries[2].order_no, undefined)
  assert.equal(page.data.orderNo, '')
  assert.equal(page.data.items.length, 1)
  assert.equal(page.data.states[''].loaded, true)
})

test('home：点击行跳详情，点申请售后跳创建页', () => {
  const env = loadPageConfig(HOME_PAGE)
  const page = createPage(env.config)

  page.goDetail({ currentTarget: { dataset: { no: 'AS 1' } } })
  page.goCreate({ currentTarget: { dataset: { order: 'SO 1' } } })

  assert.deepEqual(wxCalls.navigateTo, [
    { url: '/packages/aftersale/pages/detail/index?after_sale_no=AS%201' },
    { url: '/packages/aftersale/pages/create/index?order_no=SO%201' },
  ])
})

// ---------- index 页与订单详情入口 ----------

test('profile：功能区 goAfterSales 跳「我的售后」首页（首页重复入口已收敛）', () => {
  const env = loadPageConfig(PROFILE_PAGE)
  const page = createPage(env.config)
  assert.equal(typeof env.config.goAfterSales, 'function')

  page.goAfterSales()

  assert.deepEqual(wxCalls.navigateTo, [{ url: '/packages/aftersale/pages/home/index' }])

  const indexWxml = readFileSync(new URL('../pages/index/index.wxml', import.meta.url), 'utf8')
  assert.ok(!indexWxml.includes('我的售后'), '首页不再保留重复的「我的售后」入口')
  assert.ok(!indexWxml.includes('bindtap="goAfterSales"'), '首页不再绑定 goAfterSales')
  const profileWxml = readFileSync(new URL('../pages/profile/index.wxml', import.meta.url), 'utf8')
  assert.ok(profileWxml.includes('我的售后'))
  assert.ok(profileWxml.includes('bindtap="goAfterSales"'))
})

test('order/detail：goAfterSales 带 order_no 跳「我的售后」', () => {
  const env = loadPageConfig(ORDER_DETAIL_PAGE)
  const page = createPage(env.config)
  page.setData({ orderNo: 'SO 1' })

  page.goAfterSales()

  assert.deepEqual(wxCalls.navigateTo, [
    { url: '/packages/aftersale/pages/home/index?order_no=SO%201' },
  ])
})

test('WXML：我的页与订单详情的售后入口与处理器成对存在', () => {
  const profileWxml = readFileSync(new URL('../pages/profile/index.wxml', import.meta.url), 'utf8')
  assert.ok(profileWxml.includes('我的售后'))
  assert.ok(profileWxml.includes('bindtap="goAfterSales"'))

  const orderDetailWxml = readFileSync(
    new URL('../pages/order/detail/index.wxml', import.meta.url),
    'utf8',
  )
  assert.ok(orderDetailWxml.includes('查看售后'))
  assert.ok(orderDetailWxml.includes('bindtap="goAfterSales"'))

  const homeWxml = readFileSync(
    new URL('../packages/aftersale/pages/home/index.wxml', import.meta.url),
    'utf8',
  )
  assert.ok(homeWxml.includes('仅看该订单'))
  assert.ok(homeWxml.includes('bindtap="clearOrderFilter"'))

  const profileEnv = loadPageConfig(PROFILE_PAGE)
  assert.equal(typeof profileEnv.config.goAfterSales, 'function')
  const orderEnv = loadPageConfig(ORDER_DETAIL_PAGE)
  assert.equal(typeof orderEnv.config.goAfterSales, 'function')
})

// ---------- P2-1（复评）：举证材料回显与按本人权限下载 ----------

test('detail：回显 proof_file_ids，点击举证按本人令牌下载并打开；WXML 有举证区块', async () => {
  const env = loadPageConfig(DETAIL_PAGE)
  // 用真实 request 层的 downloadStoredFile，验证 URL 与 Authorization 头。
  env.apiStub.downloadProofFile = (fileId) => env.requestModule.downloadStoredFile(`/files/${fileId}`)
  env.apiStub.fetchAfterSale = async () =>
    makeAfterSale({ status: 'approved', allowed_actions: ['initiate_refund'], proof_file_ids: [77, 78] })
  const page = createPage(env.config)
  page.setData({ afterSaleNo: 'AS-1' })
  await page.load()

  assert.deepEqual(page.data.proofs, [
    { file_id: 77, label: '举证材料 1' },
    { file_id: 78, label: '举证材料 2' },
  ])

  await page.onOpenProof({ currentTarget: { dataset: { id: 77 } } })
  assert.equal(wxCalls.download.length, 1)
  assert.equal(wxCalls.download[0].url, '/api/v1/files/77')
  assert.equal(wxCalls.download[0].header.Authorization, 'Bearer token-1')
  assert.equal(wxCalls.openDocument.length, 1)
  assert.equal(wxCalls.openDocument[0].filePath, 'wxfile://tmp/proof-77.pdf')
  assert.equal(wxCalls.openDocument[0].showMenu, true)
  assert.equal(page.data.openingProofId, 0)
  assert.equal(env.sessionState.cleared, 0)

  const detailWxml = readFileSync(
    new URL('../packages/aftersale/pages/detail/index.wxml', import.meta.url),
    'utf8',
  )
  assert.ok(detailWxml.includes('举证材料'))
  assert.ok(detailWxml.includes('bindtap="onOpenProof"'))
  assert.ok(detailWxml.includes('data-id="{{item.file_id}}"'))
})

test('detail：举证下载 403 只在页面内提示，不清令牌不跳登录；失败后可重试', async () => {
  const env = loadPageConfig(DETAIL_PAGE)
  env.apiStub.downloadProofFile = (fileId) => env.requestModule.downloadStoredFile(`/files/${fileId}`)
  const page = createPage(env.config)
  page.setData({
    afterSaleNo: 'AS-1',
    proofs: [{ file_id: 77, label: '举证材料 1' }],
    detail: { after_sale_no: 'AS-1', order_no: 'SO-1' },
  })

  wxCalls.downloadStatus = 403
  await page.onOpenProof({ currentTarget: { dataset: { id: 77 } } })
  assert.equal(page.data.errorMessage, '无权下载该附件')
  assert.equal(wxCalls.toast[0].title, '无权下载该附件')
  assert.equal(wxCalls.openDocument.length, 0)
  assert.equal(env.sessionState.cleared, 0)
  assert.equal(wxCalls.reLaunch.length, 0)
  assert.equal(page.data.openingProofId, 0, '失败后必须复位，允许重试')

  // 网络失败同样只提示。
  wxCalls.downloadFail = true
  await page.onOpenProof({ currentTarget: { dataset: { id: 77 } } })
  assert.match(page.data.errorMessage, /附件下载失败/)
  assert.equal(wxCalls.download.length, 2)
})
