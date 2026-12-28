import { mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { describe, expect, it } from 'vitest'

import { ApiError } from '@/api/http'
import ErrorState from './ErrorState.vue'

describe('ErrorState 加载失败态', () => {
  it('主文案不暴露错误码；技术详情折叠展示错误码/请求号；重新加载触发事件', async () => {
    const error = new ApiError({
      status: 500,
      code: 'INTERNAL',
      message: '服务器内部错误',
      requestId: 'req-123',
    })
    const wrapper = mount(ErrorState, {
      props: { title: '商品列表加载失败', error },
      global: { plugins: [ElementPlus] },
    })
    const main = wrapper.find('.el-alert').text()
    expect(main).toContain('商品列表加载失败')
    expect(main).toContain('请检查网络连接后重试')
    expect(main).not.toContain('INTERNAL')
    expect(wrapper.find('[data-test="error-details"]').text()).toContain('INTERNAL')
    expect(wrapper.find('[data-test="error-details"]').text()).toContain('req-123')

    await wrapper.find('[data-test="error-retry"]').trigger('click')
    expect(wrapper.emitted('retry')).toHaveLength(1)
  })
})
