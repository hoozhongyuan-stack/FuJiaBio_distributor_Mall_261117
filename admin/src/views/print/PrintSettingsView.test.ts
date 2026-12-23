import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import PrintSettingsView from './PrintSettingsView.vue'

const api = vi.hoisted(() => ({
  fetchPrintSettings: vi.fn(),
  updatePrintSettings: vi.fn(),
  testPrintSettings: vi.fn(),
}))

vi.mock('@/api/documents', () => api)

const settings = {
  shop_name: '青屿食品商贸有限公司',
  shop_phone: '021-6000 0000',
  lines_per_page: 12,
  margin_mm: 12,
  footer_note: '本送货单为客户签收凭证，请妥善保管',
  paper_size: 'A4',
}

function mountView() {
  return mount(PrintSettingsView, { global: { plugins: [ElementPlus] } })
}

beforeEach(() => {
  vi.clearAllMocks()
  api.fetchPrintSettings.mockResolvedValue(settings)
})

describe('PrintSettingsView 布局与骨架（D 片）', () => {
  it('D 片骨架：加载态出两列 6 项表单骨架（卡内 .list-card/.blockhead），不出表单', async () => {
    api.fetchPrintSettings.mockReturnValueOnce(new Promise(() => {}))
    const wrapper = mountView()
    await flushPromises()

    const card = wrapper.find('.el-card.list-card')
    expect(card.exists()).toBe(true)
    expect(card.find('.blockhead__title').text()).toBe('打印参数')
    const skeleton = card.find('.form-skeleton')
    expect(skeleton.exists()).toBe(true)
    expect(skeleton.findAll('.form-skeleton__item')).toHaveLength(6)
    expect(skeleton.findAll('.form-skeleton__label')).toHaveLength(6)
    expect(card.find('.form').exists()).toBe(false)
  })

  it('D 片骨架同构：内容态表单 2 列 6 项、页脚说明跨两列', async () => {
    const wrapper = mountView()
    await flushPromises()

    const form = wrapper.find('.form')
    expect(form.exists()).toBe(true)
    expect(form.findAll('.el-form-item')).toHaveLength(6)
    expect(form.find('.form__item--wide').exists()).toBe(true)
    expect(wrapper.find('.form-skeleton').exists()).toBe(false)
  })
})
