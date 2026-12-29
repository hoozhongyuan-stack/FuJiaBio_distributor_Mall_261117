/**
 * 支付结果收敛 + 发票字段与文件链路专项测试（node --test）：
 * - `utils/payment.ts`：GET 终态短路、unknown GET→/sync、渠道回调与查单协同收敛、failed/closed 终态、
 *   有界确认中、查询失败不误判支付失败、401/403/404 处理、同一 payment_no 在途合并与手动重试释放；
 * - API/传输：`/payments/{payment_no}`、`/payments/{payment_no}/sync`、两个发票详情端点，
 *   以及发票文件经 `GET /files/{file_id}` 携带会话鉴权下载并打开；
 * - 页面状态机：`order/detail` 与 `order/result` 的收银台回调收敛、保留 payment_no 重试、
 *   重复点击合并、幂等键生命周期与 unknown 禁止重付；发票列表/订单详情弹层的 4 字段回显、
 *   文件下载/打开、并发去重、权限与失败重试，以及「后续批次/后续开放」占位文案清零。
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

// ---------- wx / 会话 / 请求桩 ----------

const wxState = {
  toast: [],
  clipboard: [],
  previewImage: [],
  openDocument: [],
  requestPayment: [],
  navigateTo: [],
  reLaunch: [],
  switchTab: [],
  storage: new Map(),
  keySeq: 0,
  onRequestPayment: null,
  onOpenDocument: null,
  onDownloadFile: null,
}

function resetWx() {
  wxState.toast = []
  wxState.clipboard = []
  wxState.previewImage = []
  wxState.openDocument = []
  wxState.requestPayment = []
  wxState.navigateTo = []
  wxState.reLaunch = []
  wxState.switchTab = []
  wxState.storage = new Map()
  wxState.keySeq = 0
  wxState.onRequestPayment = (options) => options.success({ errMsg: 'requestPayment:ok' })
  wxState.onOpenDocument = (options) => {
    if (typeof options.success === 'function') options.success()
  }
  wxState.onDownloadFile = null
}

globalThis.wx = {
  showToast: (options) => wxState.toast.push(options),
  setClipboardData: (options) => wxState.clipboard.push(options),
  previewImage: (options) => wxState.previewImage.push(options),
  openDocument: (options) => {
    wxState.openDocument.push(options)
    if (wxState.onOpenDocument) wxState.onOpenDocument(options)
  },
  downloadFile: (options) => {
    if (wxState.onDownloadFile) {
      wxState.onDownloadFile(options)
      return
    }
    options.success({ statusCode: 200, tempFilePath: '/tmp/downloaded' })
  },
  requestPayment: (options) => {
    wxState.requestPayment.push(options)
    if (wxState.onRequestPayment) wxState.onRequestPayment(options)
  },
  navigateTo: (options) => wxState.navigateTo.push(options),
  navigateBack: () => {},
  reLaunch: (options) => wxState.reLaunch.push(options),
  switchTab: (options) => wxState.switchTab.push(options),
  stopPullDownRefresh: () => {},
  getStorageSync: (key) => (wxState.storage.has(key) ? wxState.storage.get(key) : ''),
  setStorageSync: (key, value) => wxState.storage.set(key, value),
  removeStorageSync: (key) => wxState.storage.delete(key),
  getStorageInfoSync: () => ({ keys: [...wxState.storage.keys()] }),
}
globalThis.getApp = () => ({ globalData: { baseUrl: 'https://api.example.test', reduceMotion: false } })
globalThis.getCurrentPages = () => [{}, {}]

async function flush(rounds = 60) {
  for (let i = 0; i < rounds; i += 1) await Promise.resolve()
}

function enableTimers(t) {
  t.mock.timers.enable({ apis: ['setTimeout', 'Date'], now: new Date('2026-12-29T08:00:00Z').getTime() })
  t.after(() => t.mock.timers.reset())
}

async function drive(promise, t) {
  let done = false
  promise.then(
    () => {
      done = true
    },
    () => {
      done = true
    },
  )
  for (let i = 0; i < 80 && !done; i += 1) {
    await flush(60)
    if (!done) t.mock.timers.tick(1500)
  }
  const value = await promise
  await flush(30)
  return value
}

async function settlePage(t) {
  await flush(80)
  t.mock.timers.tick(500)
  await flush(80)
}

function deferred() {
  let resolve
  let reject
  const promise = new Promise((res, rej) => {
    resolve = res
    reject = rej
  })
  return { promise, resolve, reject }
}

function apiError(status, message, extra = {}) {
  return {
    status,
    code: status === 403 ? 'FORBIDDEN' : status === 422 ? 'VALIDATION_ERROR' : `HTTP_${status}`,
    message,
    request_id: extra.request_id ?? `req-${status}`,
    ...extra,
  }
}

function makeRequestStub() {
  return {
    describeError: (error) => ({
      message: error && error.message ? error.message : String(error),
      request_id: error && error.request_id ? error.request_id : '',
    }),
    isApiError: (error) => Boolean(error && typeof error.status === 'number'),
    isSessionTerminated: (error) =>
      Boolean(error && (error.status === 401 || (error.status === 403 && error.code === 'IDENTITY_DISABLED'))),
    newIdempotencyKey: (prefix) => {
      wxState.keySeq += 1
      return `${prefix}-key-${wxState.keySeq}`
    },
  }
}

function makeSession(overrides = {}) {
  const state = { token: 'token-1', kind: 'customer', acting: null, cleared: 0, ...overrides }
  const stub = {
    getIdentityKind: () => state.kind,
    getToken: () => state.token,
    getActingCustomerId: () => state.acting,
    setActingCustomerId: (id) => {
      state.acting = id
    },
    clearToken: () => {
      state.token = ''
      state.cleared += 1
    },
    getProfile: () => null,
    getIdentityState: () => 'ready',
  }
  return { stub, state }
}

function makeApi(overrides = {}) {
  const calls = {}
  const api = new Proxy(overrides, {
    get(target, prop) {
      if (typeof prop !== 'string') return undefined
      if (!Object.prototype.hasOwnProperty.call(target, prop)) {
        return async () => {
          throw new Error(`api.${prop} 未设置桩`)
        }
      }
      return (...args) => {
        calls[prop] = (calls[prop] || 0) + 1
        return target[prop](...args)
      }
    },
  })
  return { api, calls }
}

function loadPage(relPath, apiOverrides = {}, options = {}) {
  const { api, calls } = makeApi(apiOverrides)
  const session = makeSession(options.session ?? {})
  const request = { ...makeRequestStub(), ...(options.request ?? {}) }
  const stubs = {
    'utils/api': api,
    'utils/request': request,
    'utils/session': session.stub,
  }
  if (options.paymentModule !== undefined) stubs['utils/payment'] = options.paymentModule
  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, relPath), stubs)
  assert.notEqual(captured, null, `${relPath} 未调用 Page()`)
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }
  return { page, calls, sessionState: session.state }
}

// ---------- 数据工厂 ----------

function makePayment(paymentNo = 'ZF-1', status = 'pending', overrides = {}) {
  return {
    payment_no: paymentNo,
    order_no: 'SO-2026-0001',
    payable_cent: 12000,
    amount_cent: 12000,
    channel: 'wechat',
    status,
    transaction_id: null,
    created_at: '2026-12-29T07:50:00Z',
    paid_at: status === 'succeeded' ? '2026-12-29T08:00:00Z' : null,
    ...overrides,
  }
}

const PREPAY = {
  payment_no: 'ZF-1',
  out_trade_no: 'ZF-1',
  timeStamp: '1798512000',
  nonceStr: 'nonce-1',
  package: 'prepay_id=wx-prepay-1',
  paySign: 'sign-1',
  signType: 'RSA',
}

function makeOrder(overrides = {}) {
  return {
    order_no: 'SO-2026-0001',
    status: 'pending_payment',
    customer_status: 'pending_payment',
    channel: 'self',
    payment_method: 'online',
    warehouse_id: 1,
    goods_amount_cent: 12000,
    discount_cent: 0,
    payable_cent: 12000,
    paid_cent: 0,
    refunded_cent: 0,
    recovery_cent: 0,
    items: [
      {
        order_item_id: 11,
        product_name: '青屿小麦啤酒',
        spec_text: '500ml×12',
        unit_name: '箱',
        factor_to_base: 12,
        qty: 2,
        unit_price_cent: 6000,
        price_source: 'base',
        line_amount_cent: 12000,
        discount_share_cent: 0,
        net_amount_cent: 12000,
        delivery_fee_cent: 0,
        returned_qty: 0,
        refunded_cent: 0,
        qty_received: null,
      },
    ],
    coupons: [],
    receiver: { name: '张三', phone: '13800138000', address: '南山区科技南路 16 号' },
    expected_slot: 'pm',
    pay_deadline_at: '2026-12-29T10:00:00Z',
    timeline: [],
    delivery: null,
    documents: {
      note_no: null,
      version_no: null,
      print_status: null,
      receipt_status: null,
      collection_status: null,
    },
    after_sale_deadline_at: null,
    remark: null,
    allowed_actions: ['pay', 'cancel'],
    ...overrides,
  }
}

function makeInvoiceApplication(overrides = {}) {
  return {
    application_no: 'FP202612290001',
    order_no: 'SO-2026-0001',
    customer_id: 9,
    title_type: 'company',
    title_name: '甲便利店有限公司',
    tax_no: '91440300MA5TEST01X',
    amount_requested_cent: 12000,
    status: 'submitted',
    reject_reason: null,
    available_cent: 30000,
    reviewed_by: null,
    reviewed_at: null,
    invoice_no: null,
    invoice_status: null,
    issued_date: null,
    invoice_file_id: null,
    ...overrides,
  }
}

function makeInvoice(overrides = {}) {
  return {
    invoice_no: 'INV-2026-0001',
    application_no: 'FP202612290001',
    order_no: 'SO-2026-0001',
    invoice_type: 'special',
    amount_cent: 12000,
    red_flushed_cent: 2000,
    status: 'partially_red_flushed',
    issued_date: '2026-12-29',
    file_id: 88,
    file_version: 1,
    red_flushes: [{ red_invoice_no: 'RED-2026-01', amount_cent: 2000, reason: '部分折让', file_id: 99 }],
    ...overrides,
  }
}

// ---------- A. API / 传输与静态契约 ----------

test('API 映射：支付 GET/sync 与发票详情/文件端点走统一封装与路径编码', async () => {
  resetWx()
  const calls = []
  const requestStub = {
    get: async (p, data, extra) => {
      calls.push({ method: 'GET', p, data, extra })
      return {}
    },
    post: async (p, data, extra) => {
      calls.push({ method: 'POST', p, data, extra })
      return {}
    },
    downloadStoredFile: async (p) => {
      calls.push({ method: 'DOWNLOAD', p })
      return '/tmp/invoice.pdf'
    },
  }
  const api = loadTsModule(path.join(ROOT, 'utils/api.ts'), { 'utils/request': requestStub })

  await api.fetchPayment('ZF 1')
  await api.syncPayment('ZF/2')
  await api.fetchInvoiceApplication('FP 1')
  await api.fetchInvoice('INV/1')
  const local = await api.downloadInvoiceFile(88)

  assert.equal(local, '/tmp/invoice.pdf')
  assert.deepEqual(
    calls.map((entry) => [entry.method, entry.p]),
    [
      ['GET', '/payments/ZF%201'],
      ['POST', '/payments/ZF%2F2/sync'],
      ['GET', '/invoice-applications/FP%201'],
      ['GET', '/invoices/INV%2F1'],
      ['DOWNLOAD', '/files/88'],
    ],
  )
  // 契约未声明 /sync 的 Idempotency-Key 参数，封装不擅自注入 body 或 query。
  assert.equal(calls[1].data, undefined)
  assert.equal(calls[1].extra, undefined)
})

test('发票文件下载鉴权：GET /files/{id} 带 Bearer 与代客头，401/403/404 不匿名降级也不静默吞错', async () => {
  resetWx()
  const downloads = []
  wxState.onDownloadFile = (options) => {
    downloads.push(options)
    options.success({ statusCode: 200, tempFilePath: '/tmp/invoice-real.pdf' })
  }
  const session = makeSession({ token: 'tok-secret', acting: 42 })
  // 不桩 utils/request：同时加载真实 api.ts 与真实 request.ts，验证 downloadStoredFile 真实鉴权行为。
  const api = loadTsModule(path.join(ROOT, 'utils/api.ts'), { 'utils/session': session.stub })

  const filePath = await api.downloadInvoiceFile(88)
  assert.equal(filePath, '/tmp/invoice-real.pdf')
  assert.equal(downloads.length, 1)
  assert.ok(downloads[0].url.endsWith('/api/v1/files/88'), downloads[0].url)
  assert.equal(downloads[0].header.Authorization, 'Bearer tok-secret')
  assert.equal(downloads[0].header['X-Acting-Customer-Id'], '42')

  wxState.onDownloadFile = (options) => {
    options.success({ statusCode: 403, tempFilePath: '' })
  }
  await assert.rejects(api.downloadInvoiceFile(89), (error) => {
    assert.equal(error.status, 403)
    assert.equal(error.message, '无权下载该附件')
    return true
  })
  assert.equal(session.state.cleared, 0, '文件 403 属业务/范围外拒绝，不应误清会话')

  wxState.onDownloadFile = (options) => {
    options.success({ statusCode: 401, tempFilePath: '' })
  }
  await assert.rejects(api.downloadInvoiceFile(90), (error) => {
    assert.equal(error.status, 401)
    assert.equal(error.message, '登录已失效，请重新登录')
    return true
  })
})

test('静态与类型守卫：InvoiceApplication 4 个必填字段非可选，目标页面占位文案清零', () => {
  const read = (rel) => readFileSync(path.join(ROOT, rel), 'utf8')
  const apiSource = read('utils/api.ts')
  const block = apiSource.match(/export interface InvoiceApplication \{([\s\S]*?)\n\}/)
  assert.ok(block, '未找到 InvoiceApplication 接口')
  for (const line of [
    'invoice_no: string | null',
    'invoice_status: InvoiceStatus | null',
    'issued_date: string | null',
    'invoice_file_id: number | null',
  ]) {
    assert.ok(block[1].includes(line), `InvoiceApplication 缺少必填字段 ${line}`)
  }
  for (const field of ['invoice_no', 'invoice_status', 'issued_date', 'invoice_file_id']) {
    assert.ok(!block[1].includes(`${field}?:`), `${field} 不能声明为可选`)
  }

  for (const rel of [
    'pages/invoice/list/index.ts',
    'pages/invoice/list/index.wxml',
    'pages/order/detail/index.wxml',
  ]) {
    const source = read(rel)
    for (const banned of ['后续批次开放', '后续开放', '发票文件下载后续', '发票文件（后续开放）']) {
      assert.ok(!source.includes(banned), `${rel} 仍包含占位文案：${banned}`)
    }
  }

  const invoiceWxml = read('pages/invoice/list/index.wxml')
  assert.ok(invoiceWxml.includes('{{detailItem.invoice_no}}'))
  assert.ok(invoiceWxml.includes('{{detailItem.invoice_status_text}}'))
  assert.ok(invoiceWxml.includes('{{detailItem.issued_date}}'))
  assert.ok(invoiceWxml.includes('bindtap="onFileEntry"'))
  assert.ok(!invoiceWxml.includes('<button'))

  const detailWxml = read('pages/order/detail/index.wxml')
  assert.ok(detailWxml.includes('{{invoiceNo}}'))
  assert.ok(detailWxml.includes('{{invoiceFactStatusText}}'))
  assert.ok(detailWxml.includes('{{invoiceIssuedDate}}'))
  assert.ok(detailWxml.includes('bindtap="onOpenInvoiceFile"'))

  const paymentSource = read('utils/payment.ts')
  assert.ok(paymentSource.includes('fetchPayment') && paymentSource.includes('syncPayment'))
})

// ---------- B. utils/payment.ts 收敛纯逻辑 ----------

function loadPaymentCore(overrides = {}) {
  const requestStub = makeRequestStub()
  const api = makeApi(overrides).api
  return loadTsModule(path.join(ROOT, 'utils/payment.ts'), {
    'utils/api': api,
    'utils/request': requestStub,
  })
}

test('收敛：GET 已终态直接短路（succeeded 成功、failed/closed 失败），不再触发渠道 sync', async () => {
  resetWx()
  const core = loadPaymentCore()
  for (const [status, expectedState, expectedMessagePart] of [
    ['succeeded', 'succeeded', '支付成功'],
    ['failed', 'failed', '支付失败'],
    ['closed', 'failed', '已关闭'],
  ]) {
    let syncCalls = 0
    const result = await core.convergePayment('ZF-T', {
      getPayment: async (no) => makePayment(no, status),
      postSync: async () => {
        syncCalls += 1
        return makePayment('ZF-T', 'pending')
      },
      sleep: async () => {},
    })
    assert.equal(result.state, expectedState)
    assert.equal(result.status, status)
    assert.ok(result.message.includes(expectedMessagePart), result.message)
    assert.equal(result.queryFailed, false)
    assert.equal(syncCalls, 0, `本地已终态 ${status} 不应再打 /sync`)
  }
})

test('收敛：unknown 经 GET→/sync 到 succeeded；期间渠道回调入账由下一轮 GET 直接收敛', async () => {
  resetWx()
  const core = loadPaymentCore()
  // 1) unknown → sync 直接同步出成功
  let gets = 0
  let syncs = 0
  const first = await core.convergePayment('ZF-U1', {
    getPayment: async (no) => {
      gets += 1
      return makePayment(no, 'unknown')
    },
    postSync: async (no) => {
      syncs += 1
      return makePayment(no, 'succeeded')
    },
    sleep: async () => {},
  })
  assert.equal(first.state, 'succeeded')
  assert.equal(gets, 1)
  assert.equal(syncs, 1)

  // 2) sync 仍 pending，但下一轮 GET 命中渠道异步回调已入账 succeeded
  gets = 0
  syncs = 0
  const sleeps = []
  const second = await core.convergePayment('ZF-CB', {
    getPayment: async (no) => {
      gets += 1
      return makePayment(no, gets === 1 ? 'pending' : 'succeeded')
    },
    postSync: async (no) => {
      syncs += 1
      return makePayment(no, 'pending')
    },
    intervalMs: 250,
    sleep: async (ms) => {
      sleeps.push(ms)
    },
  })
  assert.equal(second.state, 'succeeded')
  assert.equal(gets, 2, '回调收敛靠下一轮 GET 查到')
  assert.equal(syncs, 1, '第二轮 GET 已终态后不再重复打 /sync')
  assert.deepEqual(sleeps, [250])
})

test('收敛：持续 unknown 有界停止并给明确「仍在确认中」，释放 single-flight 后可手动重试成功', async () => {
  resetWx()
  const core = loadPaymentCore()
  const sleeps = []
  let gets = 0
  let syncs = 0
  const opts = {
    maxAttempts: 3,
    intervalMs: 500,
    sleep: async (ms) => sleeps.push(ms),
    getPayment: async (no) => {
      gets += 1
      return makePayment(no, 'unknown')
    },
    postSync: async (no) => {
      syncs += 1
      return makePayment(no, 'unknown')
    },
  }
  const pending = await core.convergePayment('ZF-ALWAYS', opts)
  assert.equal(pending.state, 'confirming')
  assert.equal(pending.status, 'unknown')
  assert.equal(pending.retryable, true)
  assert.ok(pending.message.includes('仍在确认中') && pending.message.includes('请勿重复支付'))
  assert.equal(gets, 3)
  assert.equal(syncs, 3)
  assert.equal(sleeps.length, 2, '3 轮之间只间隔 2 次，结束后不无谓多睡一轮')

  // Promise 已结束，inflight Map 必须释放：后续手动重试（例如渠道回调已落账）能立即成功。
  const retried = await core.convergePayment('ZF-ALWAYS', {
    ...opts,
    getPayment: async (no) => makePayment(no, 'succeeded'),
  })
  assert.equal(retried.state, 'succeeded')
  assert.equal(gets, 3, '手动重试已查到终态，旧桩不再被调用')
})

test('收敛：同一 payment_no 并发调用合并为单次在途，不同 payment_no 互不串扰', async () => {
  resetWx()
  const core = loadPaymentCore()
  const gate = deferred()
  let syncCountA = 0
  let syncCountB = 0
  const optionsA = {
    sleep: async () => {},
    getPayment: async (no) => makePayment(no, 'unknown'),
    postSync: async (no) => {
      syncCountA += 1
      await gate.promise
      return makePayment(no, 'succeeded')
    },
  }
  const p1 = core.convergePayment('ZF-A', optionsA)
  const p2 = core.convergePayment('ZF-A', optionsA)
  assert.equal(p1, p2, '在途期间返回同一个 Promise，渠道只被查一次')

  const pB = core.convergePayment('ZF-B', {
    sleep: async () => {},
    getPayment: async (no) => makePayment(no, 'pending'),
    postSync: async (no) => {
      syncCountB += 1
      return makePayment(no, 'succeeded')
    },
  })
  await pB
  assert.equal(syncCountB, 1)
  assert.equal(syncCountA, 1)
  gate.resolve()
  const [r1, r2] = await Promise.all([p1, p2])
  assert.equal(r1.state, 'succeeded')
  assert.equal(r2.paymentNo, 'ZF-A')
  assert.equal(syncCountA, 1)
})

test('收敛：sync 瞬时失败自动重试并最终成功；持续断网只判「仍在确认中」不误报支付失败', async () => {
  resetWx()
  const core = loadPaymentCore()
  let getCount = 0
  let syncCount = 0
  const recovered = await core.convergePayment('ZF-FLAKY', {
    maxAttempts: 3,
    sleep: async () => {},
    getPayment: async (no) => {
      getCount += 1
      return makePayment(no, 'unknown')
    },
    postSync: async (no) => {
      syncCount += 1
      if (syncCount === 1) throw apiError(0, '网络连接失败')
      return makePayment(no, 'succeeded')
    },
  })
  assert.equal(recovered.state, 'succeeded')
  assert.equal(getCount, 2)
  assert.equal(syncCount, 2)

  const offline = await core.convergePayment('ZF-OFFLINE', {
    maxAttempts: 3,
    sleep: async () => {},
    getPayment: async () => {
      throw apiError(0, '网络连接失败', { request_id: 'req-offline-net' })
    },
    postSync: async () => {
      throw apiError(500, '服务暂时不可用', { request_id: 'req-sync-500' })
    },
  })
  assert.equal(offline.state, 'confirming')
  assert.equal(offline.queryFailed, true)
  assert.equal(offline.retryable, true)
  assert.equal(offline.requestId, 'req-sync-500')
  assert.ok(offline.message.includes('仍在确认中'))
  assert.ok(!offline.message.includes('支付失败'), '网络/接口失败绝不能伪装成支付单终态失败')
  assert.ok(offline.message.includes('请勿重复支付'))
})

test('收敛：401/403/404 不做自动循环打接口；空 payment_no 不打接口', async () => {
  resetWx()
  const core = loadPaymentCore()
  for (const status of [403, 404]) {
    let syncs = 0
    let sleeps = 0
    const result = await core.convergePayment(`ZF-E${status}`, {
      sleep: async () => {
        sleeps += 1
      },
      getPayment: async () => {
        throw apiError(status, status === 403 ? '仅客户本人可查询该支付单' : '支付单不存在')
      },
      postSync: async () => {
        syncs += 1
        return makePayment('ZF', 'succeeded')
      },
    })
    assert.equal(result.state, 'confirming')
    assert.equal(result.retryable, false)
    assert.ok(result.message.includes('请勿重复支付'))
    assert.equal(syncs, 0)
    assert.equal(sleeps, 0)
  }

  const auth = await core.convergePayment('ZF-401', {
    getPayment: async () => {
      throw apiError(401, '登录已失效')
    },
    postSync: async () => {
      throw new Error('不应调用')
    },
    sleep: async () => {},
  })
  assert.equal(auth.sessionTerminated, true)
  assert.equal(auth.retryable, false)

  const empty = await core.convergePayment('  ', {
    getPayment: async () => {
      throw new Error('不应调用')
    },
  })
  assert.equal(empty.retryable, false)
  assert.ok(empty.message.includes('支付单号缺失'))
})

// ---------- C. 收银台页面收敛状态机（加载真实 utils/payment.ts） ----------

async function bootOrderPage(page, t) {
  page.onLoad({ orderNo: 'SO-2026-0001' })
  await settlePage(t)
  assert.notEqual(page.data.order, null, '订单初始加载必须成功')
}

test('order/detail：收银台回调后按 payment_no 收敛成功；发起中重复点击合并，成功后刷新订单', async (t) => {
  resetWx()
  enableTimers(t)
  const gate = deferred()
  const createKeys = []
  let orderFetches = 0
  let syncCalls = 0
  let getCalls = 0

  const { page, calls } = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => {
      orderFetches += 1
      return orderFetches === 1
        ? makeOrder()
        : makeOrder({ status: 'pending_shipment', customer_status: 'pending_shipment', paid_cent: 12000, allowed_actions: [] })
    },
    createPayment: async (orderNo, key) => {
      createKeys.push(key)
      await gate.promise
      return { payment: makePayment('ZF-1', 'pending'), prepay: PREPAY }
    },
    fetchPayment: async (no) => {
      getCalls += 1
      return makePayment(no, 'unknown')
    },
    syncPayment: async (no) => {
      syncCalls += 1
      return makePayment(no, 'succeeded')
    },
  })

  await bootOrderPage(page, t)
  assert.equal(page.data.canPay, true)

  const p1 = page.onPay()
  const p2 = page.onPay()
  const p3 = page.onPay()
  await flush(20)
  assert.equal(page.data.paying, true)
  assert.equal(createKeys.length, 1, '并发重复点击只发起一次 createPayment')
  gate.resolve()
  await Promise.all([p1, p2, p3])

  assert.equal(createKeys.length, 1)
  assert.equal(wxState.requestPayment.length, 1, '收银台只拉起一次')
  assert.equal(getCalls, 1)
  assert.equal(syncCalls, 1, '点击三次也只做一条收敛链')
  assert.equal(page.data.paymentNo, 'ZF-1')
  assert.equal(page.data.paymentStatus, 'succeeded')
  assert.equal(page.data.payHint, '支付成功')
  assert.equal(page.data.paying, false)
  assert.equal(page.data.canPay, false)
  assert.equal(page.data.payKey, '')
  assert.equal(page.data.order.status, 'pending_shipment', '成功后重新拉取订单并应用真实订单状态')
  assert.ok(orderFetches >= 2)
  assert.ok(wxState.toast.some((item) => item.title === '支付成功'))
  assert.ok(calls.fetchOrder >= 2)
})

test('order/detail：收银台 fail/cancel 后仍查单收敛到失败；重新支付换新幂等键', async (t) => {
  resetWx()
  enableTimers(t)
  wxState.onRequestPayment = (options) => options.fail({ errMsg: 'requestPayment:fail cancel' })

  const keys = []
  const statusesByNo = {
    'ZF-1': 'failed',
    'ZF-2': 'succeeded',
  }
  let fetchPaymentCalls = 0
  let syncCalls = 0

  const { page } = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => makeOrder(),
    createPayment: async (orderNo, key) => {
      keys.push(key)
      const no = keys.length === 1 ? 'ZF-1' : 'ZF-2'
      return { payment: makePayment(no, 'pending'), prepay: { ...PREPAY, payment_no: no } }
    },
    fetchPayment: async (no) => {
      fetchPaymentCalls += 1
      return makePayment(no, no === 'ZF-2' ? 'succeeded' : 'pending')
    },
    syncPayment: async (no) => {
      syncCalls += 1
      return makePayment(no, statusesByNo[no])
    },
  })
  await bootOrderPage(page, t)
  await drive(page.onPay(), t)

  assert.equal(wxState.requestPayment.length, 1, 'cashier fail 回调确实触发了')
  assert.equal(fetchPaymentCalls, 1)
  assert.equal(syncCalls, 1, 'cashier 非 success 仍调用 /sync 主动查单')
  assert.equal(page.data.paymentStatus, 'failed')
  assert.ok(page.data.payHint.includes('支付失败'))
  assert.equal(page.data.canPay, true, '支付单明确失败后允许重新发起支付')
  assert.equal(page.data.payButtonText, '重新支付')
  assert.equal(page.data.canRetryPaySync, false)
  assert.equal(page.data.payKey, '', '终态失败后清空旧幂等键，避免重放旧 prepay')
  assert.ok(wxState.toast.some((item) => item.title === '支付失败'))

  wxState.onRequestPayment = (options) => options.success({ errMsg: 'requestPayment:ok' })
  await drive(page.onPay(), t)
  assert.equal(keys.length, 2)
  assert.notEqual(keys[1], keys[0], '第二次重新支付必须使用新幂等键')
  assert.equal(page.data.paymentNo, 'ZF-2')
  assert.equal(page.data.paymentStatus, 'succeeded')
  assert.equal(page.data.payHint, '支付成功')
  assert.equal(fetchPaymentCalls, 2)
  assert.equal(syncCalls, 1, '第二次 GET 已 succeeded 直接成功，无需再打 /sync')
})

test('order/detail：create 网络失败沿用原幂等键；unknown 且 prepay=null 不拉收银台直接查单收敛', async (t) => {
  resetWx()
  enableTimers(t)
  const keys = []
  let syncCalls = 0
  const { page } = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => makeOrder(),
    createPayment: async (orderNo, key) => {
      keys.push(key)
      if (keys.length === 1) throw apiError(0, '网络连接失败', { request_id: 'req-create-net' })
      return { payment: makePayment('ZF-UNK', 'unknown'), prepay: null }
    },
    fetchPayment: async (no) => makePayment(no, 'unknown'),
    syncPayment: async (no) => {
      syncCalls += 1
      return makePayment(no, 'succeeded')
    },
  })
  await bootOrderPage(page, t)

  await page.onPay()
  assert.equal(keys.length, 1)
  assert.ok(page.data.payKey !== '' && page.data.payKey === keys[0], '网络结果不明时保留同一 Idempotency-Key')
  assert.equal(page.data.errorMessage, '网络连接失败')
  assert.equal(page.data.payButtonText, '重新支付')
  assert.equal(page.data.payHint.includes('重试'), true)

  await drive(page.onPay(), t)
  assert.equal(keys.length, 2)
  assert.equal(keys[1], keys[0], '重试 create 网络失败请求必须复用原幂等键')
  assert.equal(wxState.requestPayment.length, 0, 'prepay=null / unknown 绝不调用 wx.requestPayment')
  assert.equal(syncCalls, 1)
  assert.equal(page.data.paymentNo, 'ZF-UNK')
  assert.equal(page.data.paymentStatus, 'succeeded')
  assert.equal(page.data.payHint, '支付成功')
})

test('order/detail：create 4xx/422 清键重试，409 走冲突状态刷新且不重复支付', async (t) => {
  resetWx()
  enableTimers(t)
  const keys = []
  const { page } = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => makeOrder(),
    createPayment: async (orderNo, key) => {
      keys.push(key)
      throw apiError(422, '当前支付渠道未启用')
    },
  })
  await bootOrderPage(page, t)
  await page.onPay()
  await page.onPay()
  assert.equal(keys.length, 2)
  assert.notEqual(keys[1], keys[0], '明确 422 业务拒绝后清空旧键，重试使用新幂等键')
  assert.equal(page.data.errorMessage, '当前支付渠道未启用')

  let serverOrder = makeOrder()
  let createCalls = 0
  const { page: conflictPage } = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => serverOrder,
    createPayment: async () => {
      createCalls += 1
      serverOrder = makeOrder({ status: 'pending_shipment', allowed_actions: [] })
      throw apiError(409, '订单状态不允许支付', { current_status: 'pending_shipment', allowed_actions: [] })
    },
  })
  await bootOrderPage(conflictPage, t)
  await conflictPage.onPay()
  await settlePage(t)
  assert.equal(createCalls, 1)
  assert.equal(conflictPage.data.payKey, '')
  assert.equal(conflictPage.data.canPay, false)
  assert.equal(conflictPage.data.order.status, 'pending_shipment', '冲突后触发 load 回查服务端真实订单')
})

test('order/detail：持续 unknown 禁止重复支付、payment_no 保留；手动重试合并点击并在回调到账后成功', async (t) => {
  resetWx()
  enableTimers(t)
  let serverStatus = 'unknown'
  let createCalls = 0
  let getCalls = 0
  let syncCalls = 0

  const { page } = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => makeOrder(),
    createPayment: async () => {
      createCalls += 1
      // 后端契约：订单已有在途 unknown 支付单时，即使换键 create 也返回 prepay=null + status=unknown。
      return { payment: makePayment('ZF-UNK-P', 'unknown'), prepay: null }
    },
    fetchPayment: async (no) => {
      getCalls += 1
      return makePayment(no, serverStatus)
    },
    syncPayment: async (no) => {
      syncCalls += 1
      return makePayment(no, serverStatus)
    },
  })
  await bootOrderPage(page, t)
  await drive(page.onPay(), t)

  assert.equal(createCalls, 1)
  assert.equal(wxState.requestPayment.length, 0)
  assert.equal(getCalls, 3)
  assert.equal(syncCalls, 3)
  assert.equal(page.data.paymentNo, 'ZF-UNK-P', 'payment_no 拿到后必须保留，不能丢弃')
  assert.equal(page.data.paymentStatus, 'unknown')
  assert.equal(page.data.paySyncRequired, true)
  assert.equal(page.data.canPay, false, 'unknown 未决时底部去支付必须禁用（禁止重复扣款）')
  assert.equal(page.data.canRetryPaySync, true)
  assert.ok(page.data.payHint.includes('仍在确认中'))

  // 程序化误触 onPay 也只能转入「重新确认」查原支付单，绝不新建支付单。
  await drive(page.onPay(), t)
  assert.equal(createCalls, 1, 'unknown 未决期间 onPay 不得再次调用 createPayment')

  // 模拟渠道异步回调在两次点击之间已落账：手动「重新确认」并发点两次只发一轮查询。
  serverStatus = 'succeeded'
  const getBeforeRetry = getCalls
  const syncBeforeRetry = syncCalls
  const r1 = page.onRetryPaymentSync()
  const r2 = page.onRetryPaymentSync()
  await Promise.all([r1, r2])

  assert.equal(getCalls, getBeforeRetry + 1, '并发手动重试被 paying/在途锁合并')
  assert.equal(syncCalls, syncBeforeRetry, 'GET 已查到渠道回调成功，不再多余调用 /sync')
  assert.equal(createCalls, 1)
  assert.equal(page.data.paymentStatus, 'succeeded')
  assert.equal(page.data.payHint, '支付成功')
  assert.equal(page.data.payRequestId, '')
  assert.equal(page.data.canPay, false)
})

test('order/detail：收敛查询持续断网不归因「支付失败」，保留 payment_no 与 request_id 供手动重试', async (t) => {
  resetWx()
  enableTimers(t)
  let offline = true
  let syncCalls = 0
  const { page } = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => makeOrder(),
    createPayment: async () => ({ payment: makePayment('ZF-NET', 'pending'), prepay: PREPAY }),
    fetchPayment: async (no) => {
      if (offline) throw apiError(0, '网络连接失败', { request_id: 'req-get-net' })
      return makePayment(no, 'pending')
    },
    syncPayment: async (no) => {
      syncCalls += 1
      if (offline) throw apiError(503, '服务暂时不可用', { request_id: 'req-sync-503' })
      return makePayment(no, 'succeeded')
    },
  })
  await bootOrderPage(page, t)
  await drive(page.onPay(), t)

  assert.equal(syncCalls, 3)
  assert.equal(page.data.paymentNo, 'ZF-NET')
  assert.ok(page.data.payHint.includes('仍在确认中'))
  assert.ok(!page.data.payHint.includes('支付失败'))
  assert.equal(page.data.payRequestId, 'req-sync-503')
  assert.equal(page.data.paySyncRequired, true)
  assert.equal(page.data.canPay, false)

  offline = false
  await page.onRetryPaymentSync()
  assert.equal(page.data.paymentStatus, 'succeeded')
  assert.equal(page.data.payHint, '支付成功')
  assert.equal(page.data.payRequestId, '')
})

test('order/result：同样接入真实收敛（回调失败仍查单成功、unknown 禁止重付并支持手动确认）', async (t) => {
  resetWx()
  enableTimers(t)
  wxState.onRequestPayment = (options) => options.fail({ errMsg: 'requestPayment:fail cancel' })
  let mode = 'success'

  const { page } = loadPage('pages/order/result/index.ts', {
    fetchOrder: async () => makeOrder(),
    createPayment: async () =>
      mode === 'success'
        ? { payment: makePayment('ZF-R1', 'pending'), prepay: PREPAY }
        : { payment: makePayment('ZF-R2', 'unknown'), prepay: null },
    fetchPayment: async (no) => makePayment(no, mode === 'success' ? 'unknown' : 'unknown'),
    syncPayment: async (no) =>
      mode === 'success' ? makePayment(no, 'succeeded') : makePayment(no, 'unknown'),
  })

  page.onLoad({ orderNo: 'SO-2026-0001' })
  await settlePage(t)
  await drive(page.onPay(), t)
  assert.equal(page.data.paymentNo, 'ZF-R1')
  assert.equal(page.data.payHint, '支付成功')
  assert.ok(wxState.toast.some((item) => item.title === '支付成功'))

  // 第二笔未决 unknown：按钮变为「重新确认支付结果」，主支付入口关闭。
  mode = 'unknown'
  page.setData({ canPay: true, paymentStatus: '', paySyncRequired: false, order: makeOrder() })
  await drive(page.onPay(), t)
  assert.equal(page.data.paymentNo, 'ZF-R2')
  assert.equal(page.data.canPay, false)
  assert.equal(page.data.paySyncRequired, true)
  assert.equal(page.data.canRetryPaySync, true)

  const resultWxml = readFileSync(path.join(ROOT, 'pages/order/result/index.wxml'), 'utf8')
  assert.ok(resultWxml.includes('bindtap="onRetryPaymentSync"'))
  assert.ok(resultWxml.includes('canPay && !staffViewer'))
})

// ---------- D. 发票详情与文件下载链路 ----------

test('发票列表：已开票详情并发调用申请与发票详情，回显 4 字段/红冲并鉴权下载打开 PDF', async (t) => {
  resetWx()
  enableTimers(t)
  const appNos = []
  const invoiceNos = []
  const downloaded = []

  const { page } = loadPage('pages/invoice/list/index.ts', {
    fetchMyInvoiceApplications: async () => ({
      items: [makeInvoiceApplication()],
      page: { page: 1, page_size: 20, total: 1 },
    }),
    fetchInvoiceApplication: async (no) => {
      appNos.push(no)
      return makeInvoiceApplication({
        status: 'issued',
        invoice_no: 'INV-2026-0001',
        invoice_status: 'partially_red_flushed',
        issued_date: '2026-12-29',
        invoice_file_id: 77,
      })
    },
    fetchInvoice: async (no) => {
      invoiceNos.push(no)
      return makeInvoice()
    },
    downloadInvoiceFile: async (fileId) => {
      downloaded.push(fileId)
      // 模拟服务端 Content-Disposition 无扩展名时的本地临时路径。
      return '/tmp/wx-download-invoice-88'
    },
  })

  page.onLoad({})
  await settlePage(t)
  assert.equal(page.data.items[0].invoice_no, '')

  page.onOpenDetail({ currentTarget: { dataset: { no: 'FP202612290001' } } })
  assert.equal(page.data.detailVisible, true)
  await settlePage(t)

  assert.deepEqual(appNos, ['FP202612290001'])
  assert.deepEqual(invoiceNos, ['INV-2026-0001'])
  assert.equal(page.data.detailLoading, false)
  assert.equal(page.data.detailError, '')
  assert.equal(page.data.detailItem.invoice_no, 'INV-2026-0001')
  assert.equal(page.data.detailItem.invoice_status_text, '部分红冲')
  assert.equal(page.data.detailItem.issued_date, '2026-12-29')
  assert.equal(page.data.invoiceTypeLabel, '增值税专用发票')
  assert.equal(page.data.invoiceAmountText, '120.00')
  assert.equal(page.data.redFlushedText, '20.00')
  assert.equal(page.data.redFlushes.length, 1)
  assert.equal(page.data.redFlushes[0].red_invoice_no, 'RED-2026-01')
  assert.equal(page.data.canOpenFile, true)
  assert.equal(page.data.fileId, 88, '优先使用 GET /invoices/{no} 返回的 file_id')
  assert.equal(page.data.items[0].invoice_no, 'INV-2026-0001', '详情回写的最新发票字段同步到外层列表卡片')
  assert.ok(page.data.fileNotice.includes('红冲'))
  assert.ok(!page.data.fileNotice.includes('后续'))

  // 同步连点两次：第一次已置 openingFile=true，第二次直接拦截，只下载并打开一次。
  await Promise.all([page.onFileEntry(), page.onFileEntry()])
  assert.deepEqual(downloaded, [88])
  assert.equal(wxState.openDocument.length, 1)
  assert.equal(wxState.openDocument[0].fileType, 'pdf')
  assert.equal(wxState.openDocument[0].filePath, '/tmp/wx-download-invoice-88')
  assert.equal(page.data.openingFile, false)
})

test('发票列表：文件下载并发去重、图片直预览、openDocument 失败回退预览、失败可重试', async (t) => {
  resetWx()
  enableTimers(t)
  let releaseDownload
  let downloadCalls = 0
  let nextPath = '/tmp/invoice-photo.jpg'
  let downloadError = null
  const { page } = loadPage('pages/invoice/list/index.ts', {
    fetchMyInvoiceApplications: async () => ({
      items: [makeInvoiceApplication({ status: 'issued', invoice_no: 'INV-1', invoice_file_id: 61 })],
      page: { page: 1, page_size: 20, total: 1 },
    }),
    fetchInvoiceApplication: async () =>
      makeInvoiceApplication({
        status: 'issued',
        invoice_no: 'INV-1',
        invoice_status: 'issued',
        issued_date: '2026-12-29',
        invoice_file_id: 61,
      }),
    fetchInvoice: async () =>
      makeInvoice({ invoice_no: 'INV-1', invoice_type: 'normal', status: 'issued', file_id: 61, red_flushes: [] }),
    downloadInvoiceFile: async () => {
      downloadCalls += 1
      if (downloadError !== null) throw downloadError
      if (releaseDownload !== undefined) await releaseDownload.promise
      return nextPath
    },
  })
  page.onLoad({})
  await settlePage(t)
  page.onOpenDetail({ currentTarget: { dataset: { no: 'FP202612290001' } } })
  await settlePage(t)

  // 1) 挂起中重复点击只下载一次，图片直接 previewImage
  const gate = deferred()
  releaseDownload = gate
  const d1 = page.onFileEntry()
  const d2 = page.onFileEntry()
  await flush(10)
  assert.equal(downloadCalls, 1, 'openingFile 在途守卫拦截重复点击')
  assert.equal(page.data.openingFile, true)
  releaseDownload = undefined
  gate.resolve()
  await Promise.all([d1, d2])
  assert.equal(downloadCalls, 1)
  assert.equal(wxState.previewImage.length, 1)
  assert.deepEqual(wxState.previewImage[0].urls, ['/tmp/invoice-photo.jpg'])
  assert.equal(wxState.openDocument.length, 0)
  assert.equal(page.data.openingFile, false)

  // 2) PDF 临时路径走 openDocument，fail 回调自动回退 previewImage
  nextPath = '/tmp/invoice-doc-no-ext'
  wxState.onOpenDocument = (options) => {
    if (typeof options.fail === 'function') options.fail({ errMsg: 'openDocument:fail unsupported' })
  }
  await page.onFileEntry()
  assert.equal(wxState.openDocument.length, 1)
  assert.equal(wxState.openDocument[0].fileType, 'pdf')
  assert.deepEqual(wxState.previewImage.at(-1).urls, ['/tmp/invoice-doc-no-ext'])

  // 3) 403 越权附件失败：展示明确文案、重置 openingFile，不触发清 token/跳登录，且可重试成功
  downloadError = apiError(403, '无权下载该附件')
  await page.onFileEntry()
  assert.equal(page.data.fileError, '无权下载该附件')
  assert.equal(page.data.openingFile, false)
  assert.ok(wxState.toast.some((item) => item.title === '无权下载该附件'))
  assert.equal(wxState.reLaunch.length, 0)

  downloadError = null
  nextPath = '/tmp/ok.png'
  await page.onFileEntry()
  assert.equal(page.data.fileError, '')
  assert.equal(page.data.openingFile, false)
})

test('发票列表：未开票不显示下载按钮且不请求 /invoices；申请详情失败可重试、发票详情失败保留申请附件回退', async (t) => {
  resetWx()
  enableTimers(t)
  let appMode = 'fail'
  let invShouldFail = false
  let fetchInvoiceCalls = 0
  let downloadCalls = 0

  const { page } = loadPage('pages/invoice/list/index.ts', {
    fetchMyInvoiceApplications: async () => ({
      items: [makeInvoiceApplication()],
      page: { page: 1, page_size: 20, total: 1 },
    }),
    fetchInvoiceApplication: async () => {
      if (appMode === 'fail') throw apiError(403, '仅客户本人可操作发票申请', { request_id: 'req-app-403' })
      if (appMode === 'submitted') return makeInvoiceApplication({ status: 'submitted' })
      return makeInvoiceApplication({
        status: 'issued',
        invoice_no: 'INV-FB-1',
        invoice_status: 'issued',
        issued_date: '2026-12-29',
        invoice_file_id: 72,
      })
    },
    fetchInvoice: async () => {
      fetchInvoiceCalls += 1
      if (invShouldFail) throw apiError(500, '服务暂时不可用', { request_id: 'req-inv-500' })
      return makeInvoice()
    },
    downloadInvoiceFile: async (fileId) => {
      downloadCalls += 1
      return `/tmp/f-${fileId}.pdf`
    },
  })
  page.onLoad({})
  await settlePage(t)

  // 403 内联展示，retryDetail 成功恢复
  page.onOpenDetail({ currentTarget: { dataset: { no: 'FP202612290001' } } })
  await settlePage(t)
  assert.equal(page.data.detailVisible, true)
  assert.ok(page.data.detailError.includes('仅客户本人可操作发票申请'))
  assert.equal(page.data.detailRequestId, 'req-app-403')
  assert.equal(page.data.detailLoading, false)

  appMode = 'submitted'
  page.retryDetail()
  await settlePage(t)
  assert.equal(page.data.detailError, '')
  assert.equal(page.data.canOpenFile, false)
  assert.equal(page.data.fileId, null)
  assert.ok(page.data.fileNotice.includes('开具'))
  assert.ok(!page.data.fileNotice.includes('后续'))
  await page.onFileEntry()
  assert.equal(downloadCalls, 0)
  assert.equal(fetchInvoiceCalls, 0, 'invoice_no 为 null 时不能拼 GET /invoices/{null}')
  assert.ok(!wxState.toast.at(-1).title.includes('后续'))

  // 发票详情 500：申请已有 4 字段与 invoice_file_id 仍可用于展示和下载，同时给出发票详情错误
  appMode = 'issued-fallback'
  invShouldFail = true
  page.retryDetail()
  await settlePage(t)
  assert.equal(page.data.detailError, '')
  assert.ok(page.data.fileError.includes('发票详情加载失败'))
  assert.equal(page.data.fileRequestId, 'req-inv-500')
  assert.equal(page.data.detailItem.invoice_no, 'INV-FB-1')
  assert.equal(page.data.detailItem.invoice_status_text, '已开具')
  assert.equal(page.data.canOpenFile, true)
  assert.equal(page.data.fileId, 72)
  await page.onFileEntry()
  assert.equal(downloadCalls, 1)
  assert.equal(page.data.openingFile, false)
})

test('order/detail 发票弹层：展示 4 字段并经鉴权下载打开，关闭不残留占位文案', async (t) => {
  resetWx()
  enableTimers(t)
  const app = makeInvoiceApplication({
    status: 'issued',
    invoice_no: 'INV-DETAIL-9',
    invoice_status: 'fully_red_flushed',
    issued_date: '2026-12-28',
    invoice_file_id: 66,
  })
  const downloaded = []
  const { page } = loadPage('pages/order/detail/index.ts', {
    fetchOrder: async () => makeOrder({ status: 'completed', customer_status: 'completed', allowed_actions: [] }),
    fetchMyAfterSales: async () => ({ items: [], page: { page: 1, page_size: 10, total: 0 } }),
    fetchMyInvoiceApplications: async () => ({
      items: [app],
      page: { page: 1, page_size: 50, total: 1 },
    }),
    fetchInvoiceApplication: async (no) => {
      assert.equal(no, 'FP202612290001')
      return app
    },
    downloadInvoiceFile: async (fileId) => {
      downloaded.push(fileId)
      return '/tmp/order-invoice.pdf'
    },
  })
  await bootOrderPage(page, t)
  await settlePage(t)
  assert.equal(page.data.invoiceApplicationNo, 'FP202612290001')
  assert.equal(page.data.invoiceNo, 'INV-DETAIL-9')
  assert.equal(page.data.invoiceFactStatusText, '已红冲')
  assert.equal(page.data.invoiceIssuedDate, '2026-12-28')
  assert.equal(page.data.invoiceFileId, 66)

  await page.onOpenInvoice()
  assert.equal(page.data.invoiceVisible, true)
  assert.equal(page.data.invoiceDetailView, true)
  assert.equal(page.data.invoiceError, '')
  assert.equal(page.data.invoiceNo, 'INV-DETAIL-9')

  await page.onOpenInvoiceFile()
  assert.deepEqual(downloaded, [66])
  assert.equal(wxState.openDocument.length, 1)
  assert.equal(wxState.openDocument[0].filePath, '/tmp/order-invoice.pdf')
  assert.equal(page.data.invoiceOpeningFile, false)

  page.goInvoiceList()
  assert.equal(wxState.navigateTo.length, 1)
  assert.ok(wxState.navigateTo[0].url.startsWith('/pages/invoice/list/index?order_no='))
})
