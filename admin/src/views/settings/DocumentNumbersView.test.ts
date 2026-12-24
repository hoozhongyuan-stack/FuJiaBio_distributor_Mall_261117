import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { describe, expect, it } from 'vitest'

import DocumentNumbersView from './DocumentNumbersView.vue'
import { DOCUMENT_NUMBER_RULES } from './documentNumbers'

describe('DocumentNumbersView 单据编号规则只读页', () => {
  it('展示只读声明、口径说明与全部规则，无保存按钮', async () => {
    const wrapper = mount(DocumentNumbersView, {
      global: { plugins: [ElementPlus] },
    })
    await flushPromises()
    expect(wrapper.find('[data-test="doc-no-readonly-notice"]').text()).toContain(
      '本页只读，规则变更需改代码与迁移',
    )
    const meta = wrapper.find('[data-test="doc-no-meta"]').text()
    expect(meta).toContain('取号失败不回收复用')
    expect(meta).toContain('单据创建同事务')

    const text = wrapper.find('[data-test="doc-no-table"]').text()
    for (const rule of DOCUMENT_NUMBER_RULES) {
      expect(text).toContain(rule.prefix)
      expect(text).toContain(rule.example)
    }
    expect(text).toContain('XS202612150001')
    expect(wrapper.findAll('button').some((button) => button.text().includes('保存'))).toBe(false)
  })
})
