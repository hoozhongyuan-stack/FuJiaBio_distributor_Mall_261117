/**
 * 开发期 Mock 登录断言（node --test）：develop 启用，trial/release 与缺失 API 均 fail-closed。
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
/**
 * 同一次模拟运行内复用 `utils/*` 模块实例（与小程序运行时单实例一致），
 * 避免页面、API、session 各自持有独立内存缓存而掩盖真实时序问题。
 */
const moduleCache = new Map()

function relKey(filePath) {
  return filePath.slice(ROOT.length).replace(/\\/g, '/').replace(/\.ts$/, '')
}

function loadTsModule(filePath, stubs = {}) {
  const key = relKey(filePath)
  if (Object.prototype.hasOwnProperty.call(stubs, key)) return stubs[key]
  const cacheable = key.startsWith('utils/')
  if (cacheable && moduleCache.has(key)) return moduleCache.get(key)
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
  if (cacheable) moduleCache.set(key, module.exports)
  return module.exports
}

function installWx(options = {}) {
  moduleCache.clear()
  const storage = new Map()
  const state = { navigate: [], toast: [] }
  const wx = {
    getStorageSync: (key) => (storage.has(key) ? storage.get(key) : ''),
    setStorageSync: (key, value) => {
      storage.set(key, value)
    },
    removeStorageSync: (key) => {
      storage.delete(key)
    },
    getStorageInfoSync: () => ({ keys: [...storage.keys()] }),
    navigateTo: (entry) => {
      state.navigate.push(entry)
    },
    switchTab: (entry) => {
      state.navigate.push(entry)
    },
    showToast: (entry) => {
      state.toast.push(entry)
    },
    setClipboardData: () => {},
  }
  if (options.getAccountInfoSync !== undefined) {
    wx.getAccountInfoSync = options.getAccountInfoSync
  } else if (options.envVersion !== undefined) {
    wx.getAccountInfoSync = () => ({ miniProgram: { envVersion: options.envVersion } })
  }
  if (Object.prototype.hasOwnProperty.call(options, 'getApp')) {
    if (options.getApp === null) {
      delete globalThis.getApp
    } else {
      globalThis.getApp = options.getApp
    }
  } else {
    const baseUrl = options.baseUrl === undefined ? '' : options.baseUrl
    globalThis.getApp = () => ({ globalData: { baseUrl } })
  }
  globalThis.wx = wx
  return { state, storage }
}

function loadApi(requestStub) {
  return loadTsModule(path.join(ROOT, 'utils/api.ts'), { 'utils/request': requestStub })
}

function loadAppConfig() {
  let captured = null
  globalThis.App = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, 'app.ts'))
  assert.notEqual(captured, null)
  return captured
}

function makeRequestStub() {
  const calls = []
  const stub = {
    describeError: (error) => ({
      message: error && error.message ? error.message : String(error),
      request_id: '',
    }),
    post: async (urlPath, data) => {
      calls.push({ method: 'POST', path: urlPath, data })
      return { token: 'real-token', identity_id: 2, expires_in_seconds: 600 }
    },
    get: async (urlPath, data) => {
      calls.push({ method: 'GET', path: urlPath, data })
      return {
        user_id: 2,
        identity_id: 2,
        identity_code: 'KHREAL',
        identity_kind: 'customer',
        group_name: '真实客户',
        permissions: [],
      }
    },
  }
  return { stub, calls }
}

test('devMock：仅 develop 启用，trial/release、缺失 API 与异常均 fail-closed', () => {
  const mock = loadTsModule(path.join(ROOT, 'utils/devMock.ts'))

  installWx({ envVersion: 'develop' })
  assert.equal(mock.isDevMockEnabled(), true)

  for (const envVersion of ['trial', 'release']) {
    installWx({ envVersion })
    assert.equal(mock.isDevMockEnabled(), false)
  }

  installWx({})
  assert.equal(mock.isDevMockEnabled(), false)

  installWx({
    getAccountInfoSync: () => {
      throw new Error('getAccountInfoSync unavailable')
    },
  })
  assert.equal(mock.isDevMockEnabled(), false)

  installWx({ envVersion: 'develop', baseUrl: 'https://api.example.test' })
  assert.equal(mock.isDevMockEnabled(), false)

  installWx({
    envVersion: 'develop',
    getApp: () => {
      throw new Error('getApp unavailable')
    },
  })
  assert.equal(mock.isDevMockEnabled(), false)

  installWx({ envVersion: 'develop', getApp: null })
  assert.equal(mock.isDevMockEnabled(), false)

  delete globalThis.wx
  assert.equal(mock.isDevMockEnabled(), false)
})

test('API：develop 下 miniLogin/fetchMe 返回假令牌与固定客户身份，不发真实请求', async () => {
  const { storage } = installWx({ envVersion: 'develop' })
  const { stub, calls } = makeRequestStub()
  const api = loadApi(stub)

  const login = await api.miniLogin('13800138000')
  assert.equal(login.token, 'dev-mock-token')
  assert.equal(login.identity_id, 900001)
  assert.equal(storage.get('dev_mock_token'), 'dev-mock-token')
  assert.equal(storage.has('b2b_token'), false)

  const me = await api.fetchMe()
  assert.equal(me.user_id, 900001)
  assert.equal(me.identity_id, 900001)
  assert.equal(me.identity_code, 'KHDEV000001')
  assert.equal(me.identity_kind, 'customer')
  assert.equal(calls.length, 0)
})

test('登录页：develop 显示 Mock 标识，登录后进入登录后入口', async () => {
  const { state, storage } = installWx({ envVersion: 'develop' })
  const { stub, calls } = makeRequestStub()

  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, 'pages/index/index.ts'), { 'utils/request': stub })
  assert.notEqual(captured, null)

  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }

  page.onShow()
  await new Promise((resolve) => setTimeout(resolve, 0))
  assert.equal(page.data.devMock, true)
  assert.equal(page.data.devMockNotice, '开发期 Mock 登录（baseUrl 为空、未连接后端）')
  assert.equal(page.data.loggedIn, false)

  page.onPhoneInput({ detail: { value: '13800138000' } })
  await page.onLogin()
  assert.equal(page.data.loggedIn, true)
  assert.equal(page.data.loggingIn, false)
  assert.equal(page.data.identityCode, 'KHDEV000001')
  assert.equal(page.data.identityText, '客户')
  assert.equal(page.data.groupName, '开发期 Mock 客户')
  assert.equal(storage.has('b2b_token'), false)
  assert.equal(storage.get('dev_mock_token'), 'dev-mock-token')
  assert.equal(calls.length, 0)
  assert.equal(state.toast.at(-1).title, '登录成功')

  page.data.loggedIn = false
  let capturedReload = null
  globalThis.Page = (config) => {
    capturedReload = config
  }
  loadTsModule(path.join(ROOT, 'pages/index/index.ts'), { 'utils/request': stub })
  const reloaded = { ...capturedReload, data: structuredClone(capturedReload.data) }
  reloaded.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }
  reloaded.onShow()
  await new Promise((resolve) => setTimeout(resolve, 0))
  assert.equal(reloaded.data.loggedIn, true)
  assert.equal(reloaded.data.identityCode, 'KHDEV000001')
  assert.equal(calls.length, 0)

  page.goCart()
  assert.equal(state.navigate.at(-1).url, '/pages/cart/index')
})

test('API：trial/release 不启用 Mock，miniLogin/fetchMe 仍发真实请求', async () => {
  for (const envVersion of ['trial', 'release']) {
    installWx({ envVersion })
    const { stub, calls } = makeRequestStub()
    const api = loadApi(stub)

    const login = await api.miniLogin('13800138000')
    assert.equal(login.token, 'real-token')

    const me = await api.fetchMe()
    assert.equal(me.identity_code, 'KHREAL')

    assert.deepEqual(
      calls.map((call) => ({ method: call.method, path: call.path })),
      [
        { method: 'POST', path: '/auth/mini/login' },
        { method: 'GET', path: '/auth/me' },
      ],
    )
    assert.deepEqual(calls[0].data, { phone: '13800138000' })
  }
})

test('API：无 getAccountInfoSync 或抛异常时默认关闭，仍发真实请求', async () => {
  const cases = [
    {},
    {
      getAccountInfoSync: () => {
        throw new Error('getAccountInfoSync unavailable')
      },
    },
  ]

  for (const options of cases) {
    installWx(options)
    const { stub, calls } = makeRequestStub()
    const api = loadApi(stub)

    await api.miniLogin('13800138000')
    await api.fetchMe()

    assert.deepEqual(
      calls.map((call) => call.path),
      ['/auth/mini/login', '/auth/me'],
    )
  }
})

test('API：develop 下其余接口保持真实请求，不扩大 Mock 面', async () => {
  installWx({ envVersion: 'develop' })
  const { stub, calls } = makeRequestStub()
  const api = loadApi(stub)

  await api.fetchWarehouses()
  await api.fetchCart()

  assert.deepEqual(
    calls.map((call) => `${call.method} ${call.path}`),
    ['GET /warehouses', 'GET /cart'],
  )
})

test('devMock：develop 但 baseUrl 非空时关闭，接口仍发真实请求且不复用 Mock 提示', async () => {
  installWx({ envVersion: 'develop', baseUrl: 'https://api.example.test' })
  const mock = loadTsModule(path.join(ROOT, 'utils/devMock.ts'))
  assert.equal(mock.isDevMockEnabled(), false)

  const { stub, calls } = makeRequestStub()
  const api = loadApi(stub)
  const login = await api.miniLogin('13800138000')
  assert.equal(login.token, 'real-token')
  const me = await api.fetchMe()
  assert.equal(me.identity_code, 'KHREAL')
  assert.deepEqual(
    calls.map((call) => call.path),
    ['/auth/mini/login', '/auth/me'],
  )

  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, 'pages/index/index.ts'), { 'utils/request': stub })
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }
  page.onShow()
  await new Promise((resolve) => setTimeout(resolve, 0))
  assert.equal(page.data.devMock, false)
})

test('API：develop 下存在真实令牌或假令牌不符时 fetchMe 走真实请求', async () => {
  const cases = [
    { realToken: 'real-token', mockToken: null },
    { realToken: 'real-token', mockToken: 'dev-mock-token' },
    { realToken: null, mockToken: 'not-dev-mock-token' },
  ]

  for (const item of cases) {
    const { storage } = installWx({ envVersion: 'develop' })
    if (item.realToken !== null) storage.set('b2b_token', item.realToken)
    if (item.mockToken !== null) storage.set('dev_mock_token', item.mockToken)

    const { stub, calls } = makeRequestStub()
    const api = loadApi(stub)
    const me = await api.fetchMe()

    assert.equal(me.identity_code, 'KHREAL')
    assert.deepEqual(
      calls.map((call) => call.path),
      ['/auth/me'],
    )
  }
})

test('会话：真实令牌残留时 onShow 后 Mock 登录成功并清理真实令牌', async () => {
  const { storage } = installWx({ envVersion: 'develop' })
  storage.set('b2b_token', 'real-token')
  const { stub, calls } = makeRequestStub()
  stub.get = async (urlPath, data) => {
    calls.push({ method: 'GET', path: urlPath, data })
    throw new Error('request:fail invalid url')
  }
  const api = loadApi(stub)
  const devMock = loadTsModule(path.join(ROOT, 'utils/devMock.ts'))
  let loginResult = null
  const realMiniLogin = api.miniLogin
  api.miniLogin = async (phone) => {
    loginResult = await realMiniLogin(phone)
    return loginResult
  }

  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, 'pages/index/index.ts'), { 'utils/request': stub })
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }

  page.onShow()
  await new Promise((resolve) => setTimeout(resolve, 0))
  assert.deepEqual(
    calls.map((call) => call.path),
    ['/auth/me'],
  )
  assert.equal(page.data.loggedIn, false)
  assert.equal(page.data.errorMessage, 'request:fail invalid url')
  assert.equal(page.data.devMock, false)
  assert.equal(storage.get('b2b_token'), 'real-token')

  page.onPhoneInput({ detail: { value: '13800138000' } })
  await page.onLogin()

  assert.notEqual(loginResult, null)
  assert.equal(loginResult.token, devMock.DEV_MOCK_TOKEN)
  assert.equal(storage.has('b2b_token'), false)
  assert.equal(storage.get('dev_mock_token'), devMock.DEV_MOCK_TOKEN)
  assert.deepEqual(
    calls.map((call) => call.path),
    ['/auth/me'],
  )
  assert.equal(page.data.loggedIn, true)
  assert.equal(page.data.errorMessage, '')
  assert.equal(page.data.identityCode, 'KHDEV000001')
  assert.equal(page.data.devMock, true)
})

test('启动迁移：旧版 b2b_token=dev-mock-token 被清理，baseUrl 为空时保留新假令牌 key', () => {
  const { storage } = installWx({ envVersion: 'develop', baseUrl: '' })
  storage.set('b2b_token', 'dev-mock-token')
  storage.set('dev_mock_token', 'dev-mock-token')

  const app = loadAppConfig()
  // 生产构建默认注入真实 HTTPS baseUrl；本条用例显式置空以验证「baseUrl 为空」迁移分支。
  app.globalData.baseUrl = ''
  app.onLaunch()

  assert.equal(storage.has('b2b_token'), false)
  assert.equal(storage.get('dev_mock_token'), 'dev-mock-token')
})

test('启动迁移：baseUrl 非空时清理 dev_mock_token，真实令牌保留', () => {
  const real = installWx({ envVersion: 'develop', baseUrl: 'https://api.example.test' })
  real.storage.set('b2b_token', 'real-token')
  real.storage.set('dev_mock_token', 'dev-mock-token')
  const realApp = loadAppConfig()
  realApp.globalData.baseUrl = 'https://api.example.test'
  realApp.onLaunch()
  assert.equal(real.storage.get('b2b_token'), 'real-token')
  assert.equal(real.storage.has('dev_mock_token'), false)

  const legacy = installWx({ envVersion: 'develop', baseUrl: 'https://api.example.test' })
  legacy.storage.set('b2b_token', 'dev-mock-token')
  legacy.storage.set('dev_mock_token', 'dev-mock-token')
  const legacyApp = loadAppConfig()
  legacyApp.globalData.baseUrl = 'https://api.example.test'
  legacyApp.onLaunch()
  assert.equal(legacy.storage.has('b2b_token'), false)
  assert.equal(legacy.storage.has('dev_mock_token'), false)
})

test('API：develop 下无令牌时 fetchMe 必须走真实请求', async () => {
  installWx({ envVersion: 'develop' })
  const { stub, calls } = makeRequestStub()
  const api = loadApi(stub)

  const me = await api.fetchMe()

  assert.equal(me.identity_code, 'KHREAL')
  assert.deepEqual(
    calls.map((call) => call.path),
    ['/auth/me'],
  )
})

test('登录页：真实令牌存在时不显示 Mock 提示', async () => {
  const { storage } = installWx({ envVersion: 'develop' })
  storage.set('b2b_token', 'real-token')
  const { stub, calls } = makeRequestStub()

  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, 'pages/index/index.ts'), { 'utils/request': stub })
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }

  page.onShow()
  await new Promise((resolve) => setTimeout(resolve, 0))

  assert.equal(page.data.devMock, false)
  assert.deepEqual(
    calls.map((call) => call.path),
    ['/auth/me', '/customers/me'],
  )
})

test('启动迁移：清理存储异常被 catch 后不崩溃', () => {
  installWx({ envVersion: 'develop', baseUrl: 'https://api.example.test' })
  const app = loadAppConfig()
  app.globalData.baseUrl = 'https://api.example.test'
  globalThis.wx.getStorageSync = () => {
    throw new Error('storage unavailable')
  }

  assert.doesNotThrow(() => app.onLaunch())
})

test('登录页：退出登录同时清理 b2b_token 与 dev_mock_token', () => {
  const { storage } = installWx({ envVersion: 'develop' })
  storage.set('b2b_token', 'real-token')
  storage.set('dev_mock_token', 'dev-mock-token')
  const { stub } = makeRequestStub()

  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, 'pages/index/index.ts'), { 'utils/request': stub })
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }

  page.onLogout()

  assert.equal(storage.has('b2b_token'), false)
  assert.equal(storage.has('dev_mock_token'), false)
  assert.equal(page.data.loggedIn, false)
})
