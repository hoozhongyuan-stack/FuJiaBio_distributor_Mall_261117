import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { nextTick } from 'vue'
import { createMemoryHistory, createRouter } from 'vue-router'
import { describe, expect, it, vi } from 'vitest'

vi.mock('@/stores/session', () => ({
  hasPermission: () => true,
}))

import ModuleTabs from './ModuleTabs.vue'

function newRouter() {
  const stub = { template: '<div />' }
  return createRouter({
    history: createMemoryHistory(),
    routes: [
      {
        path: '/settings/shop',
        component: stub,
        meta: { module: '设置', pageKey: 'settings-shop', pageTitle: '店铺信息' },
      },
      {
        path: '/marketing/decoration',
        component: stub,
        meta: { module: '店铺', pageKey: 'decoration-pages', pageTitle: '营销装修' },
      },
      {
        path: '/agreements',
        component: stub,
        meta: { module: '设置', pageKey: 'agreements', pageTitle: '协议管理' },
      },
    ],
  })
}

function mockOverflowLayout(
  wrapper: ReturnType<typeof mount>,
  options: { tabWidth: number; available: number; moreWidth: number },
) {
  const root = wrapper.find('.module-tabs').element as HTMLElement
  Object.defineProperty(root, 'clientWidth', {
    value: options.available,
    configurable: true,
  })
  for (const el of wrapper.findAll('[data-measure-tab]')) {
    Object.defineProperty(el.element, 'getBoundingClientRect', {
      value: () => ({ width: options.tabWidth, height: 20, top: 0, left: 0, right: 0, bottom: 0 }),
      configurable: true,
    })
  }
  const moreMeasure = wrapper.find('[data-measure-more]').element
  Object.defineProperty(moreMeasure, 'getBoundingClientRect', {
    value: () => ({
      width: options.moreWidth,
      height: 24,
      top: 0,
      left: 0,
      right: 0,
      bottom: 0,
    }),
    configurable: true,
  })
  window.dispatchEvent(new Event('resize'))
}

describe('ModuleTabs 溢出收纳（真实渲染行为）', () => {
  it('宽度不足：前 N 展示 + 中性「更多 +M」；当前页在溢出区时次级显示页名且下拉当前项选中态', async () => {
    const router = newRouter()
    await router.push('/marketing/decoration?tab=pages')
    await router.isReady()
    const wrapper = mount(ModuleTabs, {
      global: { plugins: [ElementPlus, router] },
    })
    await flushPromises()

    // 店铺 4 个页签：预算 360-80-8=272 → 2 个（200+24=224），剩 2 个进「更多」
    mockOverflowLayout(wrapper, { tabWidth: 100, available: 360, moreWidth: 80 })
    await flushPromises()
    await nextTick()
    expect(wrapper.findAll('.module-tabs .el-tabs__item')).toHaveLength(2)
    const trigger = wrapper.find('[data-test="module-tabs-more"]')
    expect(trigger.text()).toContain('更多 +2')
    expect(trigger.classes()).not.toContain('el-button--primary')
    expect(wrapper.find('[data-test="module-tabs-more-current"]').exists()).toBe(false)

    // 路由切到溢出区内的协议管理（设置模块 15 页签，可用宽度 360 → 前 2 展示，剩 13 个）
    await router.push('/agreements')
    await flushPromises()
    // 页签集合变化后重算（happy-dom 无真实布局，重新为新的测量节点注入宽度）
    mockOverflowLayout(wrapper, { tabWidth: 100, available: 360, moreWidth: 80 })
    await flushPromises()
    await nextTick()
    expect(wrapper.findAll('.module-tabs .el-tabs__item')).toHaveLength(2)
    const triggerAfterRoute = wrapper.find('[data-test="module-tabs-more"]')
    expect(triggerAfterRoute.text()).toContain('更多 +13')
    expect(triggerAfterRoute.classes()).not.toContain('el-button--primary')
    expect(wrapper.find('[data-test="module-tabs-more-current"]').text()).toContain('协议管理')
    expect(triggerAfterRoute.attributes('aria-label')).toContain('当前：协议管理')

    await triggerAfterRoute.trigger('click')
    await flushPromises()
    const items = [...document.body.querySelectorAll('.module-tabs__more-item')]
    expect(items.length).toBeGreaterThan(0)
    const current = items.find((item) => item.getAttribute('aria-current') === 'page')
    expect(current).toBeTruthy()
    expect(current?.textContent).toContain('协议管理')
    expect(current?.classList.contains('is-current')).toBe(true)
    expect(current?.hasAttribute('disabled')).toBe(false)
    // 清理 teleport 到 body 的下拉
    wrapper.unmount()
  })

  it('路由/宽度变化后重新计算页签数量', async () => {
    const router = newRouter()
    await router.push('/settings/shop?tab=shop')
    await router.isReady()
    const wrapper = mount(ModuleTabs, {
      global: { plugins: [ElementPlus, router] },
    })
    await flushPromises()
    mockOverflowLayout(wrapper, { tabWidth: 100, available: 500, moreWidth: 80 })
    await flushPromises()
    await nextTick()
    // 预算 360-80-8=272...（设置模块 15 页签：可用 500 → 前 3 展示（300+80+8=388 ≤ 500），剩 12 个）
    expect(wrapper.find('[data-test="module-tabs-more"]').text()).toContain('更多 +12')

    // 宽度变宽到 700：预算 612 → 5 个（500+96=596），剩 10 个
    mockOverflowLayout(wrapper, { tabWidth: 100, available: 700, moreWidth: 80 })
    await flushPromises()
    await nextTick()
    expect(wrapper.findAll('.module-tabs .el-tabs__item')).toHaveLength(5)
    expect(wrapper.find('[data-test="module-tabs-more"]').text()).toContain('更多 +10')

    // 路由变化触发重算：当前页在溢出区时仍保持「更多 +N」与当前页次级标记
    await router.push('/agreements')
    await flushPromises()
    await nextTick()
    expect(wrapper.find('[data-test="module-tabs-more"]').text()).toContain('更多 +10')
    expect(wrapper.find('[data-test="module-tabs-more-current"]').text()).toContain('协议管理')
  })
})
