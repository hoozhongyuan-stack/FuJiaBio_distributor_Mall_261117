import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { createMemoryHistory, createRouter } from 'vue-router'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import AdminLayout from './AdminLayout.vue'

const session = vi.hoisted(() => ({
  permissions: [] as string[],
  signOut: vi.fn(async () => {}),
}))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
  signOut: session.signOut,
  useSession: () => ({
    state: { me: { identity_code: 'T-0001' } },
    groupName: '测试组',
  }),
}))

const ALL_PERMISSIONS = [
  'order.view',
  'order.edit',
  'delivery.manage',
  'catalog.edit',
  'notification.manage',
  'print.execute',
  'archive.view',
  'report.view',
  'finance.reconcile',
  'commission.settle',
  'delivery_fee.settle',
  'purchase.view',
  'stock.operate',
  'collection.confirm',
  'receipt.confirm',
  'after_sale.view',
  'invoice.manage',
  'marketing.view',
  'marketing.decorate',
  'customer.view',
  'customer.approve',
  'customer.edit',
]

function newRouter() {
  return createRouter({
    history: createMemoryHistory(),
    routes: [
      {
        path: '/marketing/decoration',
        component: { template: '<div class="route-stub" />' },
        meta: { module: '店铺', pageKey: 'decoration-pages', pageTitle: '营销装修' },
      },
      {
        path: '/orders/:orderNo',
        component: { template: '<div class="route-stub" />' },
        meta: { module: '订单', pageKey: 'order-detail', pageTitle: '订单详情' },
      },
      {
        path: '/forbidden',
        component: { template: '<div class="route-stub" />' },
        meta: { pageKey: 'forbidden', pageTitle: '无权访问' },
      },
      {
        path: '/inventory/stock',
        component: { template: '<div class="route-stub" />' },
        meta: { module: '仓库', pageKey: 'warehouse-stock', pageTitle: '库存查询' },
      },
    ],
  })
}

async function mountLayout(initial: string) {
  const router = newRouter()
  await router.push(initial)
  await router.isReady()
  const wrapper = mount(AdminLayout, {
    global: { plugins: [ElementPlus, router] },
  })
  await flushPromises()
  return { wrapper, router }
}

beforeEach(() => {
  vi.clearAllMocks()
  session.permissions = [...ALL_PERMISSIONS]
})

describe('AdminLayout 外壳（14 模块 / 单行页签 / 面包屑）', () => {
  it('全权限渲染 14 个模块、2 条分隔线（3 段）与 13 个图标 + chevron', async () => {
    const { wrapper } = await mountLayout('/marketing/decoration?tab=pages')

    const labels = wrapper.findAll('.nav-item .nav-label').map((node) => node.text())
    expect(labels).toEqual([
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
    expect(wrapper.findAll('.nav-sep')).toHaveLength(2)
    expect(wrapper.findAll('.nav-icon')).toHaveLength(14)
    expect(wrapper.find('.nav-soon').exists()).toBe(false)
    expect(wrapper.findAll('.nav-item.is-disabled')).toHaveLength(0)
    expect(wrapper.find('.crumb-root').text()).toBe('青屿订货')
    expect(wrapper.find('.crumb-module').text()).toBe('店铺')
    expect(wrapper.find('.crumb-current').text()).toBe('营销装修')
  })

  it('店铺模块内切子页签：侧栏高亮与面包屑不变，切到素材模块才变化', async () => {
    const { wrapper, router } = await mountLayout('/marketing/decoration?tab=pages')

    expect(wrapper.findAll('.module-tabs .el-tabs__item').map((node) => node.text())).toEqual([
      '营销装修',
      'Banner',
      '导航',
      '弹窗广告',
    ])
    expect(wrapper.find('.nav-item.is-active .nav-label').text()).toBe('店铺')
    expect(wrapper.find('.crumb-module').text()).toBe('店铺')
    expect(wrapper.find('.crumb-current').text()).toBe('营销装修')

    await router.push('/marketing/decoration?tab=banners')
    await flushPromises()

    expect(wrapper.find('.nav-item.is-active .nav-label').text()).toBe('店铺')
    expect(wrapper.find('.crumb-module').text()).toBe('店铺')
    expect(wrapper.find('.crumb-current').text()).toBe('营销装修')
    expect(wrapper.find('.module-tabs .el-tabs__item.is-active').text()).toBe('Banner')

    await router.push('/marketing/decoration?tab=materials')
    await flushPromises()

    expect(wrapper.find('.nav-item.is-active .nav-label').text()).toBe('素材')
    expect(wrapper.find('.crumb-module').text()).toBe('素材')
    expect(wrapper.find('.crumb-current').text()).toBe('素材库')
    expect(wrapper.findAll('.module-tabs .el-tabs__item').map((node) => node.text())).toEqual([
      '素材库',
    ])
  })

  it('详情页与 403 不显示模块页签', async () => {
    const detail = await mountLayout('/orders/XS202612210001')
    expect(detail.wrapper.find('.module-tabs').exists()).toBe(false)
    expect(detail.wrapper.find('.crumb-root').text()).toBe('青屿订货')
    expect(detail.wrapper.find('.crumb-module').text()).toBe('订单')
    expect(detail.wrapper.find('.crumb-current').text()).toBe('订单详情')

    const forbidden = await mountLayout('/forbidden')
    expect(forbidden.wrapper.find('.module-tabs').exists()).toBe(false)
    expect(forbidden.wrapper.find('.crumb-root').text()).toBe('青屿订货')
    expect(forbidden.wrapper.find('.crumb-module').exists()).toBe(false)
    expect(forbidden.wrapper.find('.crumb-current').text()).toBe('无权访问')
  })

  it('受限权限：无可见页签的模块隐藏，分隔线按可见段生成不漂移', async () => {
    session.permissions = ['order.view']
    const { wrapper } = await mountLayout('/marketing/decoration?tab=pages')

    expect(wrapper.findAll('.nav-item .nav-label').map((node) => node.text())).toEqual([
      '工作台',
      '订单',
      '设置',
    ])
    expect(wrapper.findAll('.nav-sep')).toHaveLength(2)
  })

  it('二级页签栏按 permissionsAll 过滤：仅 cost.view 看不到库存查询，双权限才显示', async () => {
    session.permissions = ['cost.view']
    const onlyCost = await mountLayout('/inventory/stock')
    expect(onlyCost.wrapper.find('.module-tabs').exists()).toBe(false)

    session.permissions = ['price.view']
    const onlyPrice = await mountLayout('/inventory/stock')
    expect(onlyPrice.wrapper.find('.module-tabs').exists()).toBe(false)

    session.permissions = ['cost.view', 'price.view']
    const both = await mountLayout('/inventory/stock')
    expect(
      both.wrapper.findAll('.module-tabs .el-tabs__item').map((node) => node.text()),
    ).toContain('库存查询')
  })
})
