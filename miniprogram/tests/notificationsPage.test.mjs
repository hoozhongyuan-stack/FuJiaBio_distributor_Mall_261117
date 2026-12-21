/**
 * 消息中心页面行为断言（M5-03，node --test）：通知列表/已读/订阅意向开关/失败提示。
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

const wxState = { toast: [], stopPullDown: 0 }
globalThis.wx = {
  showToast: (options) => wxState.toast.push(options),
  stopPullDownRefresh: () => {
    wxState.stopPullDown += 1
  },
}

function loadPage(api) {
  const requestStub = {
    describeError: (error) => ({ message: error.message ?? String(error), request_id: 'req-1' }),
    newIdempotencyKey: (prefix) => `${prefix}-key-1`,
  }
  let captured = null
  globalThis.Page = (config) => {
    captured = config
  }
  loadTsModule(path.join(ROOT, 'pages/notifications/index.ts'), {
    'utils/api': api,
    'utils/request': requestStub,
  })
  assert.notEqual(captured, null)
  const page = { ...captured, data: structuredClone(captured.data) }
  page.setData = function setData(patch) {
    Object.assign(this.data, patch)
  }
  return page
}

function apiStub(overrides = {}) {
  const calls = { mark: [], pref: [] }
  return {
    calls,
    api: {
      fetchNotifications: async () => ({
        items: [
          {
            notification_id: 101,
            node: 'order_submitted',
            title: '订单已提交',
            body: '订单 XS1 已提交',
            status: 'sent',
            order_id: 1,
            is_read: false,
            read_at: null,
            created_at: '2026-12-21T00:00:00Z',
          },
          {
            notification_id: 102,
            node: 'coupon_arrived',
            title: '优惠券到账',
            body: '优惠券 A 已到账',
            status: 'sent',
            order_id: null,
            is_read: true,
            read_at: '2026-12-21T00:00:00Z',
            created_at: '2026-12-20T00:00:00Z',
          },
        ],
        page: { page: 1, page_size: 50, total: 2, unread: 1 },
      }),
      fetchSubscriptionPreferences: async () => ({
        items: [
          { node: 'order_submitted', subscribed: true, authorized_at: '2026-12-21T00:00:00Z', updated_at: '2026-12-21T00:00:00Z' },
          { node: 'coupon_arrived', subscribed: false, authorized_at: null, updated_at: null },
        ],
      }),
      markNotificationRead: async (id, key) => {
        calls.mark.push({ id, key })
        return {
          notification_id: id,
          node: 'order_submitted',
          title: '订单已提交',
          body: '订单 XS1 已提交',
          status: 'sent',
          order_id: 1,
          is_read: true,
          read_at: '2026-12-21T01:00:00Z',
          created_at: '2026-12-21T00:00:00Z',
        }
      },
      updateSubscriptionPreference: async (node, subscribed, key) => {
        calls.pref.push({ node, subscribed, key })
        return {
          node,
          subscribed,
          authorized_at: subscribed ? '2026-12-21T01:00:00Z' : null,
          updated_at: '2026-12-21T01:00:00Z',
        }
      },
      ...overrides,
    },
  }
}

test('消息中心：加载通知与 9 节点订阅意向', async () => {
  const { api } = apiStub()
  const page = loadPage(api)
  await page.load()
  assert.equal(page.data.loading, false)
  assert.equal(page.data.items.length, 2)
  assert.equal(page.data.unread, 1)
  assert.equal(page.data.errorMessage, '')
  assert.equal(page.data.preferences.length, 2)
  assert.equal(page.data.preferences[0].label, '订单提交')
  assert.equal(page.data.preferences[1].label, '优惠券到账')
})

test('消息中心：标记已读携带幂等键并更新未读数', async () => {
  const { api, calls } = apiStub()
  const page = loadPage(api)
  await page.load()
  await page.markRead({ currentTarget: { dataset: { id: 101 } } })
  assert.deepEqual(calls.mark, [{ id: 101, key: 'notify-read-key-1' }])
  assert.equal(page.data.items.find((item) => item.notification_id === 101).is_read, true)
  assert.equal(page.data.unread, 0)
  assert.equal(wxState.toast.at(-1).title, '已标记已读')
})

test('消息中心：切换订阅意向携带幂等键并回填授权状态', async () => {
  const { api, calls } = apiStub()
  const page = loadPage(api)
  await page.load()
  await page.togglePreference({ currentTarget: { dataset: { node: 'coupon_arrived', subscribed: false } } })
  assert.deepEqual(calls.pref, [
    { node: 'coupon_arrived', subscribed: true, key: 'notify-pref-key-1' },
  ])
  const pref = page.data.preferences.find((item) => item.node === 'coupon_arrived')
  assert.equal(pref.subscribed, true)
  assert.equal(pref.authorized_at, '2026-12-21T01:00:00Z')
  assert.equal(pref.label, '优惠券到账')
})

test('消息中心：接口失败展示错误提示且可重试', async () => {
  const { api } = apiStub({
    fetchNotifications: async () => {
      throw new Error('网络异常')
    },
  })
  const page = loadPage(api)
  await page.load()
  assert.equal(page.data.errorMessage, '网络异常')
  assert.equal(page.data.requestId, 'req-1')
  const { api: okApi, calls } = apiStub({
    markNotificationRead: async () => {
      throw new Error('已读失败')
    },
  })
  const page2 = loadPage(okApi)
  await page2.load()
  await page2.markRead({ currentTarget: { dataset: { id: 101 } } })
  assert.equal(page2.data.errorMessage, '已读失败')
  assert.equal(calls.mark.length, 0)
})
