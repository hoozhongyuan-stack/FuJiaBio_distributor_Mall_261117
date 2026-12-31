import type { RouteLocationNormalizedLoaded, RouteMeta } from 'vue-router'
import { describe, expect, it } from 'vitest'

import { ADMIN_MODULES, resolveActiveNav } from './adminNav'

function route(
  path: string,
  query: Record<string, string> = {},
  meta: RouteMeta = {},
): RouteLocationNormalizedLoaded {
  return { path, query, meta } as unknown as RouteLocationNormalizedLoaded
}

describe('adminNav 单行页签配置与 active 解析', () => {
  it('14 个一级模块按 3 段组织，全部页签 key 唯一', () => {
    expect(ADMIN_MODULES.map((item) => item.key)).toEqual([
      '工作台',
      '商品',
      '客户',
      '业务员',
      '采购',
      '仓库',
      '订单',
      '配送员',
      '财务',
      '数据',
      '店铺',
      '营销',
      '素材',
      '设置',
    ])
    expect(ADMIN_MODULES.filter((item) => item.segment === 1).map((item) => item.key)).toEqual([
      '工作台',
    ])
    expect(ADMIN_MODULES.filter((item) => item.segment === 3).map((item) => item.key)).toEqual([
      '店铺',
      '营销',
      '素材',
      '设置',
    ])
    const keys = ADMIN_MODULES.flatMap((item) => item.tabs.map((tab) => tab.key))
    expect(new Set(keys).size).toBe(keys.length)
    expect(
      ADMIN_MODULES.find((item) => item.key === '客户')?.tabs.map((tab) => tab.label),
    ).toEqual(['客户管理', '注册审核', '客户等级'])
  })

  it('原 26 个页签标签全部保留（子页签并入单行后不丢入口）', () => {
    const labels = ADMIN_MODULES.flatMap((item) => item.tabs.map((tab) => tab.label))
    const original = [
      '经营概览',
      '回收商品',
      '提成结算',
      '提成明细',
      '采购与供应商',
      '库存作业',
      '订单管理',
      '待打印队列',
      '打印工作台',
      '配送任务',
      '售后与退款',
      '发票管理',
      '配送员档案',
      '配送费结算',
      '配送费明细',
      '代收交款',
      '纸质回单',
      '客户净付款对账',
      '配送员代收对账',
      '经营报表',
      '营销装修',
      '优惠券配置',
      '素材库',
      '打印设置',
      '通知设置',
      '归档中心',
    ]
    expect(original).toHaveLength(26)
    for (const label of original) expect(labels).toContain(label)
  })

  it('每个页签的 path + query 都能解析回自身（模块 / 页签 / 面包屑稳定）', () => {
    for (const module of ADMIN_MODULES) {
      for (const tab of module.tabs) {
        const active = resolveActiveNav(
          route(tab.path, tab.query ?? {}, {
            module: module.key,
            pageKey: tab.key,
            pageTitle: tab.pageTitle ?? tab.label,
          }),
        )
        expect(active).toEqual({
          moduleKey: module.key,
          tabKey: tab.key,
          pageTitle: tab.pageTitle ?? tab.label,
        })
      }
    }
  })

  it('店铺 / 素材共享装修路由：按 query 稳定归属，切店铺子页签不跳模块', () => {
    const shopTabs = ['pages', 'banners', 'nav-items', 'popup-ads']
    for (const tab of shopTabs) {
      const active = resolveActiveNav(route('/marketing/decoration', { tab }))
      expect(active.moduleKey).toBe('店铺')
      expect(active.pageTitle).toBe('营销装修')
    }
    expect(resolveActiveNav(route('/marketing/decoration')).moduleKey).toBe('店铺')
    expect(resolveActiveNav(route('/marketing/decoration', { tab: 'materials' }))).toEqual({
      moduleKey: '素材',
      tabKey: 'decoration-materials',
      pageTitle: '素材库',
    })
  })

  it('结算 6 个 query 页签分别归属业务员 / 配送员 / 财务', () => {
    expect(resolveActiveNav(route('/settlement', { tab: 'commission' })).moduleKey).toBe('业务员')
    expect(resolveActiveNav(route('/settlement', { tab: 'commission-items' })).moduleKey).toBe(
      '业务员',
    )
    expect(resolveActiveNav(route('/settlement', { tab: 'delivery-fee' })).moduleKey).toBe('配送员')
    expect(resolveActiveNav(route('/settlement', { tab: 'delivery-fee-items' })).moduleKey).toBe(
      '配送员',
    )
    expect(resolveActiveNav(route('/settlement', { tab: 'customers' })).moduleKey).toBe('财务')
    expect(resolveActiveNav(route('/settlement', { tab: 'couriers' })).moduleKey).toBe('财务')
  })

  it('客户 3 个 query 页签稳定归属客户模块，不暴露一客一价入口', () => {
    for (const [tab, label] of [
      ['list', '客户管理'],
      ['review', '注册审核'],
      ['levels', '客户等级'],
    ] as const) {
      expect(resolveActiveNav(route('/customers', { tab }))).toEqual({
        moduleKey: '客户',
        tabKey: `customers-${tab === 'list' ? 'list' : tab}`,
        pageTitle: label,
      })
    }
    expect(resolveActiveNav(route('/customers'))).toEqual({
      moduleKey: '客户',
      tabKey: 'customers-list',
      pageTitle: '客户管理',
    })
    const labels = ADMIN_MODULES.find((item) => item.key === '客户')?.tabs.map((tab) => tab.label)
    expect(labels).not.toContain('一客一价')
  })

  it('S5 单据编号规则在设置模块下，无页面授权项（只读静态页）', () => {
    const settings = ADMIN_MODULES.find((item) => item.key === '设置')
    const tab = settings?.tabs.find((item) => item.key === 'document-numbers')
    expect(tab).toMatchObject({
      label: '单据编号规则',
      path: '/settings/document-numbers',
      permission: [],
    })
    expect(
      resolveActiveNav(
        route('/settings/document-numbers', {}, {
          module: '设置',
          pageKey: 'document-numbers',
          pageTitle: '单据编号规则',
        }),
      ),
    ).toEqual({ moduleKey: '设置', tabKey: 'document-numbers', pageTitle: '单据编号规则' })
  })

  it('第一批新增页签：拜访打卡 / 跟进记录 / 库存查询解析与入口', () => {
    expect(resolveActiveNav(route('/sales', { tab: 'visits' }))).toEqual({
      moduleKey: '业务员',
      tabKey: 'sales-visits',
      pageTitle: '拜访打卡',
    })
    expect(resolveActiveNav(route('/sales', { tab: 'follow-ups' }))).toEqual({
      moduleKey: '业务员',
      tabKey: 'sales-followups',
      pageTitle: '跟进记录',
    })
    expect(resolveActiveNav(route('/sales'))).toEqual({
      moduleKey: '业务员',
      tabKey: 'sales-visits',
      pageTitle: '拜访打卡',
    })
    expect(
      resolveActiveNav(
        route('/inventory/stock', {}, { module: '仓库', pageKey: 'warehouse-stock', pageTitle: '库存查询' }),
      ),
    ).toEqual({ moduleKey: '仓库', tabKey: 'warehouse-stock', pageTitle: '库存查询' })
    const labels = ADMIN_MODULES.flatMap((item) => item.tabs.map((tab) => tab.label))
    expect(labels).toContain('拜访打卡')
    expect(labels).toContain('跟进记录')
    expect(labels).toContain('库存查询')
    const stockTab = ADMIN_MODULES.flatMap((item) => item.tabs).find(
      (tab) => tab.key === 'warehouse-stock',
    )
    expect(stockTab?.permission).toEqual(['cost.view', 'price.view'])
    expect(stockTab?.permissionsAll).toEqual(['cost.view', 'price.view'])
  })

  it('B5 财务三页与操作日志菜单项按对应 view 权限渲染，路径可解析', () => {
    const financeTabs = ADMIN_MODULES.find((item) => item.key === '财务')?.tabs ?? []
    const settingsTabs = ADMIN_MODULES.find((item) => item.key === '设置')?.tabs ?? []

    const receipts = financeTabs.find((tab) => tab.key === 'finance-sales-receipts')
    expect(receipts).toMatchObject({
      label: '销售收款流水',
      path: '/finance/sales-receipts',
      permission: 'finance.reconcile',
    })
    expect(resolveActiveNav(route('/finance/sales-receipts'))).toEqual({
      moduleKey: '财务',
      tabKey: 'finance-sales-receipts',
      pageTitle: '销售收款流水',
    })

    const recovery = financeTabs.find((tab) => tab.key === 'finance-recovery-records')
    expect(recovery?.permission).toBe('finance.reconcile')
    expect(resolveActiveNav(route('/finance/recovery-records')).tabKey).toBe('finance-recovery-records')

    const variance = financeTabs.find((tab) => tab.key === 'finance-variance-register')
    expect(variance?.permission).toBe('finance.reconcile')
    expect(resolveActiveNav(route('/finance/variance-register')).tabKey).toBe('finance-variance-register')

    const audit = settingsTabs.find((tab) => tab.key === 'settings-audit-logs')
    expect(audit).toMatchObject({
      label: '操作日志',
      path: '/settings/audit-logs',
      permission: 'audit.view',
    })
    expect(resolveActiveNav(route('/settings/audit-logs'))).toEqual({
      moduleKey: '设置',
      tabKey: 'settings-audit-logs',
      pageTitle: '操作日志',
    })
  })

  it('B5 采购模块新增「手工入库」页签，位于退货单之后、付款之前', () => {
    const purchaseTabs = ADMIN_MODULES.find((item) => item.key === '采购')?.tabs ?? []
    const labels = purchaseTabs.map((tab) => tab.label)
    expect(labels).toContain('手工入库')
    expect(labels.indexOf('退货单')).toBeLessThan(labels.indexOf('手工入库'))
    expect(labels.indexOf('手工入库')).toBeLessThan(labels.indexOf('付款/收回退款'))
    expect(purchaseTabs.find((tab) => tab.key === 'purchase-manual-stock-in')).toMatchObject({
      label: '手工入库',
    })
  })

  it('B4 新增页签：商品管理/商品分类/业务员档案/权限组/设置三段与凭据/协议', () => {
    const labels = ADMIN_MODULES.flatMap((item) => item.tabs.map((tab) => tab.label))
    for (const label of [
      '商品管理',
      '商品分类',
      '业务员档案',
      '子账号与权限组',
      '店铺信息',
      '交易设置',
      '支付设置',
      '小程序设置',
      '地图凭据',
      '协议管理',
    ]) {
      expect(labels).toContain(label)
    }
    const tabs = ADMIN_MODULES.flatMap((item) => item.tabs)
    expect(tabs.find((tab) => tab.key === 'products-list')).toMatchObject({
      path: '/products',
      permission: 'catalog.edit',
    })
    expect(tabs.find((tab) => tab.key === 'products-categories')).toMatchObject({
      path: '/products/categories',
      permission: 'catalog.edit',
    })
    expect(tabs.find((tab) => tab.key === 'salesmen')).toMatchObject({
      path: '/salesmen',
      permission: 'salesman.manage',
    })
    expect(tabs.find((tab) => tab.key === 'permission-groups')).toMatchObject({
      path: '/permission-groups',
      permission: 'admin.permission',
    })
    expect(tabs.find((tab) => tab.key === 'agreements')).toMatchObject({
      path: '/agreements',
      permission: 'agreement.manage',
    })
    // 店铺/交易/支付三段共用单一路由 `/settings/shop`，仅 query.tab 区分
    const shopTabs = tabs.filter((tab) =>
      ['settings-shop', 'settings-trade', 'settings-payment'].includes(tab.key),
    )
    expect(shopTabs).toHaveLength(3)
    for (const tab of shopTabs) {
      expect(tab.path).toBe('/settings/shop')
      expect(tab.permission).toBe('settings.manage')
    }
    expect(resolveActiveNav(route('/settings/shop'))).toEqual({
      moduleKey: '设置',
      tabKey: 'settings-shop',
      pageTitle: '店铺信息',
    })
    expect(resolveActiveNav(route('/settings/shop', { tab: 'trade' }))).toEqual({
      moduleKey: '设置',
      tabKey: 'settings-trade',
      pageTitle: '交易设置',
    })
    expect(resolveActiveNav(route('/settings/shop', { tab: 'payment' }))).toEqual({
      moduleKey: '设置',
      tabKey: 'settings-payment',
      pageTitle: '支付设置',
    })
  })

  it('M2 配置中心页签：位于设置模块，任一设置权限可渲染，路由可解析', () => {
    const tabs = ADMIN_MODULES.flatMap((item) => item.tabs)
    expect(tabs.find((tab) => tab.key === 'settings-config-center')).toMatchObject({
      label: '配置中心',
      path: '/settings/config-center',
      permission: ['settings.manage', 'settings.credentials.manage'],
    })
    expect(resolveActiveNav(route('/settings/config-center'))).toEqual({
      moduleKey: '设置',
      tabKey: 'settings-config-center',
      pageTitle: '配置中心',
    })
  })

  it('详情页与 403 不解析出页签', () => {
    expect(resolveActiveNav(route('/orders/XS202612210001'))).toEqual({
      moduleKey: '订单',
      tabKey: '',
      pageTitle: '订单详情',
    })
    expect(resolveActiveNav(route('/delivery/tasks/PT202612210001'))).toEqual({
      moduleKey: '订单',
      tabKey: '',
      pageTitle: '配送任务详情',
    })
    expect(resolveActiveNav(route('/forbidden'))).toEqual({
      moduleKey: null,
      tabKey: '',
      pageTitle: '无权访问',
    })
  })
})
