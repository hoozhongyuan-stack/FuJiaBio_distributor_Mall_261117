/**
 * B-14 生产微信登录与生产构建注入断言（node --test）。
 *
 * 覆盖：
 * - `wxLoginCode`（`wx.login` 成功/失败/空 code/超长 code、不落存储不打印）；
 * - `miniWechatLogin`（真实 `utils/request.ts` 走 `wx.request` 的 URL/body/skipAuthRedirect，不进本地 devMock）；
 * - 入口页 `onWechatLogin` / `onGetPhoneNumber` / `onLogin`（三端分流、未绑手机号引导、code2Session 失败不回退手机号直登、冲突提示）；
 * - `scripts/build-config.mjs` 生产 HTTPS 域名与真实 AppID fail-closed 校验、`MP_BASE_URL`/`MP_APPID` 覆盖、urlCheck 恒 true 与合法域名清单。
 */
import assert from 'node:assert/strict'
import { execFileSync, spawnSync } from 'node:child_process'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import path from 'node:path'
import test from 'node:test'
import { fileURLToPath, pathToFileURL } from 'node:url'
import ts from 'typescript'

import {
  legalDomainEntries,
  resolveConfig,
  runBuild,
  validateAppId,
  validateBaseUrl,
} from '../scripts/build-config.mjs'

const baseRequire = createRequire(import.meta.url)
const ROOT = fileURLToPath(new URL('../', import.meta.url))
const PROD_BASE_URL = 'https://car.aition.art'
const PROD_APPID = 'wx04619aa796c2188f'

function loadTsFactory() {
  const moduleCache = new Map()
  function relKey(filePath) {
    return filePath.slice(ROOT.length).replace(/\\/g, '/').replace(/\.ts$/, '')
  }
  function loadTsModule(filePath) {
    const key = relKey(filePath)
    if (moduleCache.has(key)) return moduleCache.get(key)
    const source = readFileSync(filePath, 'utf8')
    const { outputText } = ts.transpileModule(source, {
      compilerOptions: { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2020 },
    })
    const module = { exports: {} }
    moduleCache.set(key, module.exports)
    const requireFn = (specifier) => {
      if (!specifier.startsWith('.')) return baseRequire(specifier)
      const withExt = specifier.endsWith('.ts') ? specifier : `${specifier}.ts`
      const resolved = fileURLToPath(new URL(withExt, pathToFileURL(filePath)))
      return loadTsModule(resolved)
    }
    new Function('exports', 'require', 'module', outputText)(module.exports, requireFn, module)
    return module.exports
  }
  return { loadTsModule, clear: () => moduleCache.clear() }
}

/**
 * 构造一套隔离的小程序运行时：`wx.request` 由 `onRequest(entry, respond, fail)` 决定响应。
 */
function makeRuntime(options = {}) {
  const envVersion = options.envVersion ?? 'release'
  const baseUrl = options.baseUrl ?? PROD_BASE_URL
  const { loadTsModule } = loadTsFactory()
  const storage = new Map()
  const state = {
    requests: [],
    toasts: [],
    reLaunches: [],
    navigateTo: [],
    switchTab: [],
    loginCalls: 0,
    storageWrites: [],
  }
  const loginCodes = Array.isArray(options.loginCodes) ? options.loginCodes.slice() : []
  const defaultLoginCode = options.defaultLoginCode ?? 'wx-login-code-default-01'

  const wx = {
    getStorageSync: (key) => (storage.has(key) ? storage.get(key) : ''),
    setStorageSync: (key, value) => {
      storage.set(key, value)
      state.storageWrites.push({ key, value })
    },
    removeStorageSync: (key) => {
      storage.delete(key)
    },
    getStorageInfoSync: () => ({ keys: [...storage.keys()] }),
    showToast: (entry) => {
      state.toasts.push(entry)
    },
    reLaunch: (entry) => {
      state.reLaunches.push(entry)
    },
    navigateTo: (entry) => {
      state.navigateTo.push(entry)
    },
    switchTab: (entry) => {
      state.switchTab.push(entry)
    },
    setClipboardData: () => {},
    getAccountInfoSync: () => ({ miniProgram: { envVersion, appId: PROD_APPID } }),
    login: (opts) => {
      state.loginCalls += 1
      const next = loginCodes.length > 0 ? loginCodes.shift() : defaultLoginCode
      if (options.loginImpl) {
        options.loginImpl(opts, next)
        return
      }
      if (next instanceof Error) {
        if (opts.fail) opts.fail({ errMsg: next.message })
        return
      }
      if (opts.success) opts.success({ code: next, errMsg: 'login:ok' })
    },
    request: (opts) => {
      const entry = { url: opts.url, method: opts.method, data: opts.data, header: opts.header }
      state.requests.push(entry)
      const respond = (statusCode, data, header = {}) => {
        if (opts.success) opts.success({ statusCode, data, header })
      }
      const fail = (errMsg) => {
        if (opts.fail) opts.fail({ errMsg })
      }
      if (options.onRequest) {
        options.onRequest(entry, respond, fail)
        return
      }
      respond(200, { items: [], page: { page: 1, page_size: 6, total: 0 } })
    },
  }

  globalThis.wx = wx
  globalThis.getApp = () => ({ globalData: { baseUrl } })

  let capturedApp = null
  globalThis.App = (cfg) => {
    capturedApp = cfg
  }
  loadTsModule(path.join(ROOT, 'app.ts'))

  let capturedPage = null
  globalThis.Page = (cfg) => {
    capturedPage = cfg
  }
  loadTsModule(path.join(ROOT, 'pages/index/index.ts'))
  const page = {
    ...capturedPage,
    data: JSON.parse(JSON.stringify(capturedPage.data)),
    setData(patch) {
      Object.assign(this.data, patch)
    },
  }

  return {
    wx,
    page,
    app: capturedApp,
    state,
    storage,
    loadTsModule,
  }
}

function loginBody(identityKind, token = `token-${identityKind}-0001`) {
  return {
    token,
    identity_id: 1001,
    expires_in_seconds: 43200,
    identity_kind: identityKind,
    group_name: identityKind === 'salesperson' ? '销售一组' : '',
    permissions: [],
    data_scope: null,
    can_view_cost: false,
  }
}

function meBody(identityKind) {
  return {
    identity_id: 1001,
    identity_code: `ID-${identityKind}`,
    identity_kind: identityKind,
    group_name: identityKind === 'salesperson' ? '销售一组' : '',
    permissions: [],
  }
}

// ---------- 生产构建产物与配置一致性 ----------

test('生产配置：app.ts 默认注入真实 HTTPS baseUrl，project.config.json 真实 AppID 且 urlCheck 开启', () => {
  const rt = makeRuntime()
  const prodJson = JSON.parse(readFileSync(path.join(ROOT, 'config/production.json'), 'utf8'))
  const projectConfig = JSON.parse(readFileSync(path.join(ROOT, 'project.config.json'), 'utf8'))

  assert.equal(prodJson.baseUrl, PROD_BASE_URL)
  assert.equal(prodJson.appid, PROD_APPID)
  assert.equal(prodJson.urlCheck, true)
  assert.equal(rt.app.globalData.baseUrl, PROD_BASE_URL)
  assert.match(rt.app.globalData.baseUrl, /^https:\/\//)
  assert.equal(projectConfig.appid, PROD_APPID)
  assert.equal(projectConfig.setting.urlCheck, true)

  const buildConfig = rt.loadTsModule(path.join(ROOT, 'utils/buildConfig.ts'))
  assert.equal(buildConfig.BUILD_BASE_URL, PROD_BASE_URL)
  assert.equal(buildConfig.BUILD_APPID, PROD_APPID)
})

test('入口页 WXML 默认展示微信登录主按钮，生产绑定面板含 getPhoneNumber 授权按钮', () => {
  const wxml = readFileSync(path.join(ROOT, 'pages/index/index.wxml'), 'utf8')
  assert.ok(wxml.includes('bindtap="onWechatLogin"'))
  assert.ok(wxml.includes('open-type="getPhoneNumber"'))
  assert.ok(wxml.includes('bindgetphonenumber="onGetPhoneNumber"'))
  assert.ok(wxml.includes('wx:if="{{needBindPhone || devMock}}"'))
})

// ---------- wxLoginCode ----------

test('wxLoginCode：成功返回 trim 后的 code，不写入存储也不打印日志', async () => {
  const rt = makeRuntime({ loginCodes: ['  0a1b2c-login-code  '] })
  const logs = []
  const original = {
    log: console.log,
    info: console.info,
    warn: console.warn,
    error: console.error,
  }
  console.log = (...args) => logs.push(args.join(' '))
  console.info = (...args) => logs.push(args.join(' '))
  console.warn = (...args) => logs.push(args.join(' '))
  console.error = (...args) => logs.push(args.join(' '))
  try {
    const { wxLoginCode } = rt.loadTsModule(path.join(ROOT, 'utils/wxLogin.ts'))
    const code = await wxLoginCode()
    assert.equal(code, '0a1b2c-login-code')
  } finally {
    Object.assign(console, original)
  }
  assert.deepEqual(logs, [])
  assert.deepEqual(rt.state.storageWrites, [])
  assert.equal(rt.state.requests.length, 0)
})

test('wxLoginCode：wx.login fail、空 code、超长 code 均拒绝且不泄露原始 errmsg/code', async () => {
  const cases = [
    { errMsg: 'login:fail internal secret-detail-xyz' },
    { code: '   ' },
    { code: `c${'x'.repeat(128)}` },
  ]
  for (const outcome of cases) {
    const rt = makeRuntime({
      loginImpl: (opts) => {
        if (outcome.errMsg !== undefined) {
          if (opts.fail) opts.fail({ errMsg: outcome.errMsg })
        } else if (opts.success) {
          opts.success({ code: outcome.code })
        }
      },
    })
    const { wxLoginCode } = rt.loadTsModule(path.join(ROOT, 'utils/wxLogin.ts'))
    await assert.rejects(
      () => wxLoginCode(),
      (err) => {
        assert.ok(err instanceof Error)
        if (outcome.errMsg) assert.equal(err.message.includes('secret-detail-xyz'), false)
        if (outcome.code && outcome.code.trim().length > 0) {
          assert.equal(err.message.includes(outcome.code.trim()), false)
        }
        return true
      },
    )
    assert.deepEqual(rt.state.storageWrites, [])
  }
})

// ---------- miniWechatLogin（真实请求层） ----------

test('miniWechatLogin：POST /auth/mini/login 只发送非空字段，绕过本地 devMock，并记录 identity_kind', async () => {
  const rt = makeRuntime({
    // 即便满足 devMock 条件（develop + baseUrl 为空），微信登录也绝不走本地 Mock。
    baseUrl: '',
    envVersion: 'develop',
    onRequest: (entry, respond) => {
      respond(200, loginBody('customer'), { 'x-request-id': 'req-b14-1' })
    },
  })
  const api = rt.loadTsModule(path.join(ROOT, 'utils/api.ts'))
  const session = rt.loadTsModule(path.join(ROOT, 'utils/session.ts'))

  await api.miniWechatLogin({ code: 'code-only-01', phone: '', phone_code: undefined })
  await api.miniWechatLogin({ code: 'code-bind-02', phone_code: 'phone-dyn-01' })
  await api.miniWechatLogin({ code: 'code-plain-03', phone: '13800138000' })

  assert.equal(rt.state.requests.length, 3)
  assert.deepEqual(
    rt.state.requests.map((r) => [r.url, r.method, r.data]),
    [
      ['/api/v1/auth/mini/login', 'POST', { code: 'code-only-01' }],
      ['/api/v1/auth/mini/login', 'POST', { code: 'code-bind-02', phone_code: 'phone-dyn-01' }],
      ['/api/v1/auth/mini/login', 'POST', { code: 'code-plain-03', phone: '13800138000' }],
    ],
  )
  assert.equal(session.getIdentityKind(), 'customer')
  assert.equal(rt.state.reLaunches.length, 0)
})

test('miniWechatLogin：401 AUTH_MINI_CODE_INVALID 因 skipAuthRedirect 不清旧令牌、不触发全局跳转', async () => {
  const rt = makeRuntime({
    onRequest: (entry, respond) => {
      respond(
        401,
        { code: 'AUTH_MINI_CODE_INVALID', message: '小程序登录凭证无效，请重新登录', request_id: 'req-b14-401' },
        { 'x-request-id': 'req-b14-401' },
      )
    },
  })
  const session = rt.loadTsModule(path.join(ROOT, 'utils/session.ts'))
  session.setToken('existing-session-token')

  const api = rt.loadTsModule(path.join(ROOT, 'utils/api.ts'))
  await assert.rejects(
    () => api.miniWechatLogin({ code: 'bad-code' }),
    (err) => {
      assert.equal(err.status, 401)
      assert.equal(err.code, 'AUTH_MINI_CODE_INVALID')
      assert.equal(err.request_id, 'req-b14-401')
      return true
    },
  )
  assert.equal(session.getToken(), 'existing-session-token')
  assert.deepEqual(rt.state.reLaunches, [])
})

// ---------- 入口页：onWechatLogin 三端分流与失败路径 ----------

test('onWechatLogin：已绑定客户纯 code 静默登录，拉取 /auth/me 并恢复首屏状态', async () => {
  const rt = makeRuntime({
    defaultLoginCode: 'silent-code-customer',
    onRequest: (entry, respond) => {
      if (entry.url.endsWith('/auth/mini/login')) {
        respond(200, loginBody('customer', 'session-token-cust'))
        return
      }
      if (entry.url.endsWith('/auth/me')) {
        respond(200, meBody('customer'))
        return
      }
      respond(200, { items: [], page: { page: 1, page_size: 6, total: 0 }, slots: [] })
    },
  })
  await rt.page.onWechatLogin()
  // 等待 loadCustomerName / loadHomeContent 微任务收尾
  await new Promise((resolve) => setImmediate(resolve))

  const loginCalls = rt.state.requests.filter((r) => r.url.endsWith('/auth/mini/login'))
  assert.equal(loginCalls.length, 1)
  assert.deepEqual(loginCalls[0].data, { code: 'silent-code-customer' })
  assert.equal(rt.state.requests[0].url, `${PROD_BASE_URL}/api/v1/auth/mini/login`)

  const meCall = rt.state.requests.find((r) => r.url.endsWith('/auth/me'))
  assert.ok(meCall)
  assert.equal(meCall.header.Authorization, 'Bearer session-token-cust')
  assert.equal(rt.page.data.loggedIn, true)
  assert.equal(rt.page.data.loggingIn, false)
  assert.equal(rt.page.data.needBindPhone, false)
  assert.equal(rt.page.data.isSalesman, false)
  assert.equal(rt.page.data.isCourier, false)
  assert.equal(rt.page.data.identityCode, 'ID-customer')
  assert.deepEqual(rt.state.reLaunches, [])
})

test('onWechatLogin：业务员登录后按角色 reLaunch 到业务员工作台，配送员标记 isCourier', async () => {
  for (const kind of ['salesperson', 'courier']) {
    const rt = makeRuntime({
      defaultLoginCode: `code-${kind}`,
      onRequest: (entry, respond) => {
        if (entry.url.endsWith('/auth/mini/login')) {
          respond(200, loginBody(kind))
          return
        }
        if (entry.url.endsWith('/auth/me')) {
          respond(200, meBody(kind))
          return
        }
        respond(200, { items: [], page: { page: 1, page_size: 6, total: 0 }, slots: [] })
      },
    })
    await rt.page.onWechatLogin()
    await new Promise((resolve) => setImmediate(resolve))
    assert.equal(rt.page.data.loggedIn, true)
    if (kind === 'salesperson') {
      assert.equal(rt.page.data.isSalesman, true)
      assert.deepEqual(rt.state.reLaunches, [{ url: '/packages/salesman/pages/home/index' }])
    } else {
      assert.equal(rt.page.data.isCourier, true)
      assert.deepEqual(rt.state.reLaunches, [])
    }
  }
})

test('onWechatLogin：未绑定手机号返回 422 WECHAT_PHONE_UNBOUND 时展示授权绑定面板，不回退手机号直登', async () => {
  const rt = makeRuntime({
    defaultLoginCode: 'unbound-openid-code',
    onRequest: (entry, respond) => {
      respond(
        422,
        {
          code: 'WECHAT_PHONE_UNBOUND',
          message: '当前微信尚未绑定可用手机号，请授权手机号后重试',
          request_id: 'req-unbound-01',
          details: [{ field: 'phone', reason: '当前微信尚未绑定可用手机号，请授权手机号后重试' }],
        },
        { 'x-request-id': 'req-unbound-01' },
      )
    },
  })
  await rt.page.onWechatLogin()

  assert.equal(rt.page.data.needBindPhone, true)
  assert.equal(rt.page.data.loggingIn, false)
  assert.equal(rt.page.data.loggedIn, false)
  assert.equal(rt.page.data.errorMessage, '')
  assert.ok(rt.page.data.phoneBindHint.includes('微信手机号授权'))
  assert.equal(rt.state.requests.length, 1)
  assert.deepEqual(rt.state.requests[0].data, { code: 'unbound-openid-code' })
  assert.equal(rt.storage.has('b2b_token'), false)
})

test('onWechatLogin：code2Session 失败 401 展示后端文案且绝不回退手机号直登', async () => {
  const rt = makeRuntime({
    defaultLoginCode: 'expired-or-bad-code',
    onRequest: (entry, respond) => {
      respond(
        401,
        { code: 'AUTH_MINI_CODE_INVALID', message: '小程序登录凭证无效，请重新登录', request_id: 'req-code-fail' },
        { 'x-request-id': 'req-code-fail' },
      )
    },
  })
  rt.page.setData({ phone: '13800138000' })
  await rt.page.onWechatLogin()

  assert.equal(rt.page.data.loggedIn, false)
  assert.equal(rt.page.data.needBindPhone, false)
  assert.equal(rt.page.data.loggingIn, false)
  assert.equal(rt.page.data.errorMessage, '小程序登录凭证无效，请重新登录')
  assert.equal(rt.page.data.requestId, 'req-code-fail')
  assert.equal(rt.state.requests.length, 1)
  assert.deepEqual(rt.state.requests[0].data, { code: 'expired-or-bad-code' })
  assert.equal(rt.storage.has('b2b_token'), false)
})

test('onWechatLogin：wx.login 自身失败时不发送后端请求', async () => {
  const rt = makeRuntime({
    loginCodes: [new Error('login:fail secret-inner')],
  })
  await rt.page.onWechatLogin()
  assert.equal(rt.state.requests.length, 0)
  assert.equal(rt.page.data.loggingIn, false)
  assert.equal(rt.page.data.loggedIn, false)
  assert.ok(rt.page.data.errorMessage.length > 0)
  assert.equal(rt.page.data.errorMessage.includes('secret-inner'), false)
})

// ---------- 入口页：onGetPhoneNumber 授权绑号与冲突 ----------

test('onGetPhoneNumber：拿到 detail.code 后重新取 wx.login code 并提交 phone_code 完成首绑登录', async () => {
  const rt = makeRuntime({
    loginCodes: ['fresh-wx-code-after-auth-1'],
    onRequest: (entry, respond) => {
      if (entry.url.endsWith('/auth/mini/login')) {
        respond(200, loginBody('customer', 'token-after-bind'))
        return
      }
      if (entry.url.endsWith('/auth/me')) {
        respond(200, meBody('customer'))
        return
      }
      respond(200, { items: [], page: { page: 1, page_size: 6, total: 0 }, slots: [] })
    },
  })
  rt.page.setData({ needBindPhone: true, phoneBindHint: '请授权' })
  await rt.page.onGetPhoneNumber({ detail: { code: 'phone-dynamic-code-xyz' } })
  await new Promise((resolve) => setImmediate(resolve))

  const loginCalls = rt.state.requests.filter((r) => r.url.endsWith('/auth/mini/login'))
  assert.equal(loginCalls.length, 1)
  assert.deepEqual(loginCalls[0].data, { code: 'fresh-wx-code-after-auth-1', phone_code: 'phone-dynamic-code-xyz' })
  assert.equal(rt.state.loginCalls, 1)
  assert.equal(rt.page.data.loggedIn, true)
  assert.equal(rt.page.data.needBindPhone, false)
  assert.equal(rt.page.data.phoneBindHint, '')
})

test('onGetPhoneNumber：用户拒绝授权（无 detail.code）只提示 toast，不发请求、不改登录态', async () => {
  const rt = makeRuntime()
  for (const event of [{}, { detail: {} }, { detail: { code: '  ' } }, undefined]) {
    await rt.page.onGetPhoneNumber(event)
  }
  assert.equal(rt.state.requests.length, 0)
  assert.equal(rt.state.loginCalls, 0)
  assert.equal(rt.state.toasts.length, 4)
  for (const toast of rt.state.toasts) {
    assert.equal(toast.title, '未授权手机号，请重试')
  }
  assert.equal(rt.page.data.loggingIn, false)
  assert.equal(rt.page.data.loggedIn, false)
})

test('onGetPhoneNumber：绑定冲突 409 WECHAT_BINDING_CONFLICT 展示冲突文案且不写会话令牌', async () => {
  const rt = makeRuntime({
    onRequest: (entry, respond) => {
      respond(409, {
        code: 'WECHAT_BINDING_CONFLICT',
        message: '当前微信已绑定其他手机号或身份，请联系管理员处理',
        request_id: 'req-conflict-01',
      })
    },
  })
  rt.page.setData({ needBindPhone: true })
  await rt.page.onGetPhoneNumber({ detail: { code: 'phone-code-conflict' } })

  assert.equal(rt.page.data.loggedIn, false)
  assert.equal(rt.page.data.loggingIn, false)
  assert.equal(rt.page.data.errorMessage, '当前微信已绑定其他手机号或身份，请联系管理员处理')
  assert.equal(rt.page.data.requestId, 'req-conflict-01')
  assert.equal(rt.storage.has('b2b_token'), false)
})

// ---------- 入口页：明文手机号分支仅限非生产 ----------

test('onLogin：needBindPhone 下明文手机号生产被拒（WECHAT_PHONE_UNBOUND）时提示改用微信授权', async () => {
  const rt = makeRuntime({
    onRequest: (entry, respond) => {
      respond(422, {
        code: 'WECHAT_PHONE_UNBOUND',
        message: '当前微信尚未绑定可用手机号，请授权手机号后重试',
        request_id: 'req-plain-denied',
      })
    },
  })
  rt.page.setData({ needBindPhone: true, phone: '13800138000' })
  await rt.page.onLogin()

  assert.equal(rt.state.requests.length, 1)
  assert.deepEqual(rt.state.requests[0].data, { code: 'wx-login-code-default-01', phone: '13800138000' })
  assert.equal(rt.page.data.loggedIn, false)
  assert.equal(rt.page.data.loggingIn, false)
  assert.ok(rt.page.data.errorMessage.includes('生产环境请使用「微信手机号授权」按钮'))
})

test('onLogin：needBindPhone 下非生产明文手机号绑定成功；非绑定态保留原手机号直登行为', async () => {
  const rt = makeRuntime({
    baseUrl: 'https://staging.fujiabio.cn',
    envVersion: 'develop',
    onRequest: (entry, respond) => {
      if (entry.url.endsWith('/auth/mini/login')) {
        respond(200, loginBody('courier', 'dev-token-1'))
        return
      }
      if (entry.url.endsWith('/auth/me')) {
        respond(200, meBody('courier'))
        return
      }
      respond(200, { items: [], page: { page: 1, page_size: 6, total: 0 }, slots: [] })
    },
  })
  rt.page.setData({ needBindPhone: true, canBindPlainPhone: true, phone: '13900139000' })
  await rt.page.onLogin()
  assert.deepEqual(rt.state.requests[0].data, { code: 'wx-login-code-default-01', phone: '13900139000' })
  assert.equal(rt.page.data.loggedIn, true)
  assert.equal(rt.page.data.isCourier, true)

  const direct = makeRuntime({
    onRequest: (entry, respond) => {
      if (entry.url.endsWith('/auth/mini/login')) {
        respond(200, loginBody('customer', 'dev-direct-token'))
        return
      }
      respond(200, meBody('customer'))
    },
  })
  direct.page.setData({ needBindPhone: false, devMock: false, phone: '13800138000' })
  await direct.page.onLogin()
  assert.deepEqual(direct.state.requests[0].data, { phone: '13800138000' })
  assert.equal(direct.page.data.loggedIn, true)
})

// ---------- build-config.mjs 校验与环境注入 ----------

test('validateBaseUrl：生产只放行 HTTPS 根域名，拒绝 http/IP/localhost/example/路径/query/hash/非443端口', () => {
  assert.equal(validateBaseUrl('https://car.aition.art', 'production'), 'https://car.aition.art')
  assert.equal(validateBaseUrl('https://mall.fujiabio.cn/', 'production'), 'https://mall.fujiabio.cn')
  const invalid = [
    '',
    '   ',
    'http://mall.fujiabio.cn',
    'https://127.0.0.1',
    'https://[::1]',
    'https://localhost',
    'https://example.com',
    'https://api.example.org',
    'https://foo.example.test',
    'https://mall.local',
    'https://user:pass@mall.fujiabio.cn',
    'https://mall.fujiabio.cn/api',
    'https://mall.fujiabio.cn?x=1',
    'https://mall.fujiabio.cn#frag',
    'https://mall.fujiabio.cn:8443',
    'not-a-url',
  ]
  for (const value of invalid) {
    assert.throws(() => validateBaseUrl(value, 'production'), undefined, `应拒绝：${value}`)
  }
})

test('validateBaseUrl：development 允许空串与回环 http，仍拒绝非回环明文 http', () => {
  assert.equal(validateBaseUrl('', 'development'), '')
  assert.equal(validateBaseUrl('http://127.0.0.1:8080', 'development'), 'http://127.0.0.1:8080')
  assert.equal(validateBaseUrl('http://localhost:8080', 'development'), 'http://localhost:8080')
  assert.throws(() => validateBaseUrl('http://mall.fujiabio.cn', 'development'))
})

test('validateAppId：放行真实 AppID，拒绝 touristappid、占位 AppID 与格式错误', () => {
  assert.equal(validateAppId(PROD_APPID, 'production'), PROD_APPID)
  assert.equal(validateAppId('wx1111222233334444', 'production'), 'wx1111222233334444')
  for (const bad of ['touristappid', 'wx0123456789abcdef', 'wx0000000000000000', 'wx123', 'WX04619AA796C2188F', '']) {
    assert.throws(() => validateAppId(bad, 'production'), undefined, `应拒绝：${bad}`)
  }
})

test('resolveConfig：默认读取 config/production.json，MP_BASE_URL / MP_APPID 环境变量覆盖优先且 urlCheck 恒 true', () => {
  const defaults = resolveConfig({ mode: 'production', env: {} })
  assert.deepEqual(defaults, { mode: 'production', baseUrl: PROD_BASE_URL, appid: PROD_APPID, urlCheck: true })

  const overridden = resolveConfig({
    mode: 'production',
    env: { MP_BASE_URL: 'https://mall.fujiabio.cn/', MP_APPID: 'wx1111222233334444' },
  })
  assert.equal(overridden.baseUrl, 'https://mall.fujiabio.cn')
  assert.equal(overridden.appid, 'wx1111222233334444')
  assert.equal(overridden.urlCheck, true)

  assert.throws(() => resolveConfig({ mode: 'production', env: { MP_BASE_URL: 'http://mall.fujiabio.cn' } }))
  assert.throws(() => resolveConfig({ mode: 'production', env: { MP_APPID: 'touristappid' } }))
  assert.throws(() => resolveConfig({ mode: 'staging', env: {} }))
})

test('构建产物一致性：runBuild check 模式与 CLI --check 通过，并输出 request/uploadFile/downloadFile 三类合法域名', () => {
  const checked = runBuild({ mode: 'production', env: {}, check: true })
  assert.equal(checked.config.baseUrl, PROD_BASE_URL)
  assert.equal(checked.config.appid, PROD_APPID)

  const domains = legalDomainEntries(checked.config.baseUrl)
  assert.deepEqual(domains, [
    { kind: 'request', domain: PROD_BASE_URL },
    { kind: 'uploadFile', domain: PROD_BASE_URL },
    { kind: 'downloadFile', domain: PROD_BASE_URL },
  ])

  const stdout = execFileSync(process.execPath, ['scripts/build-config.mjs', '--mode', 'production', '--check'], {
    cwd: ROOT,
    encoding: 'utf8',
  })
  for (const kind of ['request', 'uploadFile', 'downloadFile']) {
    assert.ok(stdout.includes(`- ${kind}: ${PROD_BASE_URL}`), `CLI 输出缺少 ${kind} 域名：${stdout}`)
  }

  const badRun = spawnSync(process.execPath, ['scripts/build-config.mjs', '--mode', 'production', '--check'], {
    cwd: ROOT,
    env: { ...process.env, MP_BASE_URL: 'http://127.0.0.1:8080' },
    encoding: 'utf8',
  })
  assert.notEqual(badRun.status, 0)
})
