import { createMemoryHistory } from 'vue-router'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { clearToken, setToken } from '@/api/http'

const session = vi.hoisted(() => ({
  permissions: [] as string[],
  fail: false,
  loaded: 0,
}))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
  loadSession: vi.fn(async () => {
    session.loaded += 1
    if (session.fail) throw new Error('会话失效')
    return null
  }),
}))

const { createAdminRouter } = await import('./index')

function newRouter() {
  return createAdminRouter(createMemoryHistory())
}

beforeEach(() => {
  clearToken()
  session.permissions = []
  session.fail = false
  session.loaded = 0
})

describe('后台路由守卫', () => {
  it('未登录访问受保护路由 → 跳登录页并带 redirect', async () => {
    const router = newRouter()
    await router.push('/purchase')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/login')
    expect(router.currentRoute.value.query.redirect).toBe('/purchase')
    expect(session.loaded).toBe(0)
  })

  it('公开路由（登录页）不需要令牌', async () => {
    const router = newRouter()
    await router.push('/login')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/login')
  })

  it('会话拉取失败 → 跳登录页', async () => {
    setToken('token-1')
    session.fail = true
    const router = newRouter()
    await router.push('/orders')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/login')
    expect(router.currentRoute.value.query.redirect).toBe('/orders')
  })

  it('缺少 meta.permission 授权项 → 403 页', async () => {
    setToken('token-1')
    session.permissions = ['order.view']
    const router = newRouter()
    await router.push('/purchase')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/forbidden')
  })

  it('具备授权项 → 正常进入页面', async () => {
    setToken('token-1')
    session.permissions = ['purchase.view', 'stock.operate']
    const router = newRouter()
    await router.push('/stock-ops')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/stock-ops')
    expect(session.loaded).toBeGreaterThan(0)
  })

  it('结算页不设单一授权项（逐页签由后端 403 判定）', async () => {
    setToken('token-1')
    session.permissions = ['finance.reconcile']
    const router = newRouter()
    await router.push('/settlement')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/settlement')
  })

  it('经营报表页不设单一授权项（报表/导出逐页签由后端 403 判定）', async () => {
    setToken('token-1')
    session.permissions = ['export.execute']
    const router = newRouter()
    await router.push('/reports')
    await router.isReady()

    expect(router.currentRoute.value.path).toBe('/reports')
  })

  it('客户模块三页需 customer.view：缺权限去 403，有权限进入 /customers', async () => {
    setToken('token-1')
    session.permissions = ['order.view']
    const denied = newRouter()
    await denied.push('/customers')
    await denied.isReady()
    expect(denied.currentRoute.value.path).toBe('/forbidden')

    session.permissions = ['customer.view']
    const allowed = newRouter()
    await allowed.push('/customers?tab=review')
    await allowed.isReady()
    expect(allowed.currentRoute.value.path).toBe('/customers')
    expect(allowed.currentRoute.value.query.tab).toBe('review')
  })

  it('工作台与归档页不设单一授权项（按模块权限裁剪 / 逐页签后端 403）', async () => {
    setToken('token-1')
    session.permissions = ['archive.view']
    const router = newRouter()
    await router.push('/dashboard')
    await router.isReady()
    expect(router.currentRoute.value.path).toBe('/dashboard')

    await router.push('/archive')
    await router.isReady()
    expect(router.currentRoute.value.path).toBe('/archive')
  })

  it('S5 单据编号规则页不设授权项：任意登录员工可进入', async () => {
    setToken('token-1')
    session.permissions = ['order.view']
    const router = newRouter()
    await router.push('/settings/document-numbers')
    await router.isReady()
    expect(router.currentRoute.value.path).toBe('/settings/document-numbers')
  })

  it('B4 新增页面：按授权项守卫，设置三段共用 /settings/shop', async () => {
    setToken('token-1')
    session.permissions = ['order.view']
    for (const path of [
      '/products',
      '/products/categories',
      '/salesmen',
      '/permission-groups',
      '/settings/shop',
      '/settings/miniprogram',
      '/settings/map',
      '/agreements',
    ]) {
      const denied = newRouter()
      await denied.push(path)
      await denied.isReady()
      expect(denied.currentRoute.value.path, path).toBe('/forbidden')
    }

    session.permissions = ['catalog.edit']
    for (const path of ['/products', '/products/categories']) {
      const allowed = newRouter()
      await allowed.push(path)
      await allowed.isReady()
      expect(allowed.currentRoute.value.path, path).toBe(path)
    }

    session.permissions = ['salesman.manage']
    const salesmen = newRouter()
    await salesmen.push('/salesmen')
    await salesmen.isReady()
    expect(salesmen.currentRoute.value.path).toBe('/salesmen')

    session.permissions = ['admin.permission']
    const groups = newRouter()
    await groups.push('/permission-groups')
    await groups.isReady()
    expect(groups.currentRoute.value.path).toBe('/permission-groups')

    session.permissions = ['settings.manage']
    for (const path of ['/settings/shop?tab=payment', '/settings/miniprogram', '/settings/map']) {
      const allowed = newRouter()
      await allowed.push(path)
      await allowed.isReady()
      expect(allowed.currentRoute.value.path).toBe(path.split('?')[0])
    }

    session.permissions = ['agreement.manage']
    const agreements = newRouter()
    await agreements.push('/agreements')
    await agreements.isReady()
    expect(agreements.currentRoute.value.path).toBe('/agreements')
  })

  it('M2 配置中心：settings.manage 或 settings.credentials.manage 任一可进入，其他权限去 403', async () => {
    setToken('token-1')
    session.permissions = ['order.view']
    const denied = newRouter()
    await denied.push('/settings/config-center')
    await denied.isReady()
    expect(denied.currentRoute.value.path).toBe('/forbidden')

    for (const permission of ['settings.manage', 'settings.credentials.manage']) {
      session.permissions = [permission]
      const allowed = newRouter()
      await allowed.push('/settings/config-center')
      await allowed.isReady()
      expect(allowed.currentRoute.value.path, permission).toBe('/settings/config-center')
    }
  })

  it('第一批新增页面：/sales 需 sales.edit，/inventory/stock 需 cost.view + price.view', async () => {
    setToken('token-1')
    session.permissions = ['order.view']
    const denied = newRouter()
    await denied.push('/sales')
    await denied.isReady()
    expect(denied.currentRoute.value.path).toBe('/forbidden')

    session.permissions = ['sales.edit']
    const sales = newRouter()
    await sales.push('/sales?tab=follow-ups')
    await sales.isReady()
    expect(sales.currentRoute.value.path).toBe('/sales')
    expect(sales.currentRoute.value.query.tab).toBe('follow-ups')

    session.permissions = ['sales.edit']
    const stockDenied = newRouter()
    await stockDenied.push('/inventory/stock')
    await stockDenied.isReady()
    expect(stockDenied.currentRoute.value.path).toBe('/forbidden')

    session.permissions = ['price.view']
    const stockPriceOnly = newRouter()
    await stockPriceOnly.push('/inventory/stock')
    await stockPriceOnly.isReady()
    expect(stockPriceOnly.currentRoute.value.path).toBe('/forbidden')

    session.permissions = ['cost.view']
    const stockCostOnly = newRouter()
    await stockCostOnly.push('/inventory/stock')
    await stockCostOnly.isReady()
    expect(stockCostOnly.currentRoute.value.path).toBe('/forbidden')

    session.permissions = ['cost.view', 'price.view']
    const stock = newRouter()
    await stock.push('/inventory/stock')
    await stock.isReady()
    expect(stock.currentRoute.value.path).toBe('/inventory/stock')
  })

  it('B5 三财务页：缺对应 view 权限直访去 403，有权限进入', async () => {
    setToken('token-1')
    session.permissions = ['order.view']

    const denied = newRouter()
    await denied.push('/finance/sales-receipts')
    await denied.isReady()
    expect(denied.currentRoute.value.path).toBe('/forbidden')

    session.permissions = ['finance.reconcile']
    const receipts = newRouter()
    await receipts.push('/finance/sales-receipts')
    await receipts.isReady()
    expect(receipts.currentRoute.value.path).toBe('/finance/sales-receipts')

    session.permissions = ['finance.reconcile']
    const recovery = newRouter()
    await recovery.push('/finance/recovery-records')
    await recovery.isReady()
    expect(recovery.currentRoute.value.path).toBe('/finance/recovery-records')

    session.permissions = ['finance.reconcile']
    const variance = newRouter()
    await variance.push('/finance/variance-register')
    await variance.isReady()
    expect(variance.currentRoute.value.path).toBe('/finance/variance-register')
  })

  it('B5 操作日志：缺 audit.view 直访去 403，有权限进入 /settings/audit-logs', async () => {
    setToken('token-1')
    session.permissions = ['order.view']

    const denied = newRouter()
    await denied.push('/settings/audit-logs')
    await denied.isReady()
    expect(denied.currentRoute.value.path).toBe('/forbidden')

    session.permissions = ['audit.view']
    const allowed = newRouter()
    await allowed.push('/settings/audit-logs')
    await allowed.isReady()
    expect(allowed.currentRoute.value.path).toBe('/settings/audit-logs')
  })
})
