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

function installWx(options = {}) {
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
  globalThis.wx = wx
  return { state, storage }
}

function loadApi(requestStub) {
  return loadTsModule(path.join(ROOT, 'utils/api.ts'), { 'utils/request': requestStub })
}

function makeRequestStub() {
  const calls = []
  const stub = {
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

  delete globalThis.wx
  assert.equal(mock.isDevMockEnabled(), false)
})

test('API：develop 下 miniLogin/fetchMe 返回假令牌与固定客户身份，不发真实请求', async () => {
  installWx({ envVersion: 'develop' })
  const { stub, calls } = makeRequestStub()
  const api = loadApi(stub)

  const login = await api.miniLogin('13800138000')
  assert.equal(login.token, 'dev-mock-token')
  assert.equal(login.identity_id, 900001)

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
  assert.equal(page.data.devMockNotice, '开发期 Mock 登录，未连接后端')
  assert.equal(page.data.loggedIn, false)

  page.onPhoneInput({ detail: { value: '13800138000' } })
  await page.onLogin()
  assert.equal(page.data.loggedIn, true)
  assert.equal(page.data.loggingIn, false)
  assert.equal(page.data.identityCode, 'KHDEV000001')
  assert.equal(page.data.identityText, '客户')
  assert.equal(page.data.groupName, '开发期 Mock 客户')
  assert.equal(storage.get('b2b_token'), 'dev-mock-token')
  assert.equal(calls.length, 0)
  assert.equal(state.toast.at(-1).title, '登录成功')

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
