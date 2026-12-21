import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus, { ElMessage, ElMessageBox } from 'element-plus'
import { beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { CouponBatch, CouponConfig, CustomerLevel } from '@/api/types'
import { hasPermission } from '@/stores/session'

import CouponListView from './CouponListView.vue'

const hoisted = vi.hoisted(() => ({
  routerReplace: vi.fn(),
  permissions: new Set<string>(['marketing.view', 'marketing.edit']),
}))

vi.mock('vue-router', () => ({
  useRouter: () => ({ replace: hoisted.routerReplace }),
}))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => hoisted.permissions.has(code),
}))

vi.mock('@/api/endpoints', () => ({
  fetchCoupons: vi.fn(),
  fetchLevels: vi.fn(),
  createCoupon: vi.fn(),
  changeCouponStatus: vi.fn(),
  fetchCouponBatches: vi.fn(),
  createCouponBatch: vi.fn(),
  withdrawCouponBatch: vi.fn(),
}))

vi.mock('element-plus', async (importOriginal) => {
  const actual = await importOriginal<typeof import('element-plus')>()
  return {
    ...actual,
    ElMessage: { success: vi.fn(), warning: vi.fn(), error: vi.fn() },
    ElMessageBox: { prompt: vi.fn() },
  }
})

import {
  createCouponBatch,
  fetchCouponBatches,
  fetchCoupons,
  fetchLevels,
  withdrawCouponBatch,
} from '@/api/endpoints'

const mockedFetchCoupons = vi.mocked(fetchCoupons)
const mockedFetchLevels = vi.mocked(fetchLevels)
const mockedFetchCouponBatches = vi.mocked(fetchCouponBatches)
const mockedCreateCouponBatch = vi.mocked(createCouponBatch)
const mockedWithdrawCouponBatch = vi.mocked(withdrawCouponBatch)
const mockedMessage = vi.mocked(ElMessage, true)
const mockedPrompt = vi.mocked(ElMessageBox.prompt)

function coupon(): CouponConfig {
  return {
    coupon_id: 7,
    name: '新客券',
    kind: 'no_threshold',
    face_cent: 1000,
    threshold_cent: 0,
    total_qty: 10,
    issued_qty: 1,
    remaining_qty: 9,
    per_user_limit: 1,
    claim_start_at: null,
    claim_end_at: null,
    valid_from: '2026-12-20T00:00:00Z',
    valid_to: '2026-12-31T00:00:00Z',
    status: 'active',
    level_ids: [1],
    category_ids: [],
    sku_ids: [],
  }
}

function batch(overrides: Partial<CouponBatch> = {}): CouponBatch {
  return {
    batch_no: 'FF202612210001',
    coupon_id: 7,
    target_type: 'customers',
    target_ref: '',
    target_count: 3,
    deducted_qty: 3,
    success_count: 1,
    fail_count: 2,
    restored_qty: 0,
    voided_instances: 0,
    occupied_skipped: 0,
    used_untouched: 0,
    status: 'issued',
    issued_by: 1,
    created_at: '2026-12-21T02:00:00Z',
    withdrawn_at: null,
    ...overrides,
  }
}

function mountView() {
  return mount(CouponListView, {
    global: {
      plugins: [ElementPlus],
      stubs: { teleport: true, ElSelect: true, ElOption: true },
    },
  })
}

function buttonByText(wrapper: ReturnType<typeof mountView>, text: string) {
  const button = wrapper.findAll('button').find((item) => item.text().includes(text))
  if (!button) throw new Error(`找不到按钮：${text}`)
  return button
}

function apiError(
  status: number,
  code: string,
  message: string,
  extra: { details?: { field: string; reason: string }[]; currentStatus?: string; allowedActions?: string[] } = {},
): ApiError {
  return new ApiError({
    status,
    code,
    message,
    requestId: `req-${status}`,
    currentStatus: extra.currentStatus,
    allowedActions: extra.allowedActions,
    details: extra.details,
  })
}

describe('CouponListView 定向发放批次（M5-00 组件挂载）', () => {
  beforeEach(() => {
    vi.clearAllMocks()
    hoisted.permissions = new Set(['marketing.view', 'marketing.edit'])
    hoisted.routerReplace.mockResolvedValue(undefined)
    mockedFetchCoupons.mockResolvedValue({
      items: [coupon()],
      page: { page: 1, page_size: 20, total: 1 },
    } as never)
    mockedFetchLevels.mockResolvedValue({
      items: [{ level_id: 1, name: 'A 级' } as CustomerLevel],
    } as never)
    mockedFetchCouponBatches.mockResolvedValue({
      items: [batch()],
      page: { page: 1, page_size: 20, total: 1 },
    } as never)
    mockedCreateCouponBatch.mockResolvedValue(batch({ success_count: 1, fail_count: 0 }))
    mockedWithdrawCouponBatch.mockResolvedValue(
      batch({
        status: 'withdrawn',
        withdrawn_at: '2026-12-21T03:00:00Z',
        restored_qty: 0,
        voided_instances: 1,
        occupied_skipped: 1,
        used_untouched: 1,
      }),
    )
  })

  it('挂载后渲染券列表与批次台账（目标/计数/状态/操作）', async () => {
    const wrapper = mountView()
    await flushPromises()
    const text = wrapper.text()
    expect(text).toContain('新客券')
    expect(text).toContain('定向发放批次')
    expect(text).toContain('FF202612210001')
    expect(text).toContain('指定客户')
    expect(text).toContain('目标 3 / 成功 1 / 失败 2')
    expect(text).toContain('已发放')
    expect(buttonByText(wrapper, '新建发放').exists()).toBe(true)
    expect(buttonByText(wrapper, '撤回').exists()).toBe(true)
    expect(hasPermission('marketing.edit')).toBe(true)
  })

  it('只读账号（无 marketing.edit）看不到发放/撤回入口', async () => {
    hoisted.permissions = new Set(['marketing.view'])
    const wrapper = mountView()
    await flushPromises()
    expect(wrapper.text()).toContain('FF202612210001')
    expect(wrapper.findAll('button').some((item) => item.text().includes('新建发放'))).toBe(false)
    expect(wrapper.findAll('button').some((item) => item.text().includes('撤回'))).toBe(false)
  })

  it('发放对话框：校验表单并提交（带幂等键），成功后关闭并刷新', async () => {
    const wrapper = mountView()
    await flushPromises()
    await buttonByText(wrapper, '新建发放').trigger('click')
    expect(wrapper.text()).toContain('定向发放优惠券')

    const vm = wrapper.vm as unknown as {
      batchForm: { couponId: number | null; targetType: string; customerIdsText: string; targetRef: string }
    }
    vm.batchForm.couponId = 7
    vm.batchForm.targetType = 'customers'
    vm.batchForm.customerIdsText = '11, 12 11'
    await buttonByText(wrapper, '确认发放').trigger('click')
    await flushPromises()

    expect(mockedCreateCouponBatch).toHaveBeenCalledTimes(1)
    const [payload, key] = mockedCreateCouponBatch.mock.calls[0]!
    expect(payload).toEqual({ coupon_id: 7, target_type: 'customers', customer_ids: [11, 12] })
    expect(key).toMatch(/^coupon-batch-/)
    expect(mockedMessage.success).toHaveBeenCalled()
    expect(mockedFetchCouponBatches.mock.calls.length).toBeGreaterThanOrEqual(2)
    expect((wrapper.vm as unknown as { batchDialogVisible: boolean }).batchDialogVisible).toBe(false)
  })

  it('发放 422：按 details 字段提示错误且保持对话框', async () => {
    mockedCreateCouponBatch.mockRejectedValueOnce(
      apiError(422, 'VALIDATION_FAILED', '参数校验失败', {
        details: [{ field: 'coupon_id', reason: '可发余量 1 不足本次目标 3 人' }],
      }),
    )
    const wrapper = mountView()
    await flushPromises()
    await buttonByText(wrapper, '新建发放').trigger('click')
    const vm = wrapper.vm as unknown as {
      batchForm: { couponId: number | null; targetType: string; customerIdsText: string }
    }
    vm.batchForm.couponId = 7
    vm.batchForm.targetType = 'customers'
    vm.batchForm.customerIdsText = '1,2,3'
    await buttonByText(wrapper, '确认发放').trigger('click')
    await flushPromises()
    expect(mockedMessage.error).toHaveBeenCalledWith('coupon_id：可发余量 1 不足本次目标 3 人')
    expect((wrapper.vm as unknown as { batchDialogVisible: boolean }).batchDialogVisible).toBe(true)
  })

  it('发放 409：读顶层 current_status/allowed_actions 提示并刷新', async () => {
    mockedCreateCouponBatch.mockRejectedValueOnce(
      apiError(409, 'STATE_CONFLICT', '状态冲突', {
        currentStatus: 'draft',
        allowedActions: ['active', 'ended'],
      }),
    )
    const wrapper = mountView()
    await flushPromises()
    await buttonByText(wrapper, '新建发放').trigger('click')
    const vm = wrapper.vm as unknown as {
      batchForm: { couponId: number | null; targetType: string; customerIdsText: string }
    }
    vm.batchForm.couponId = 7
    vm.batchForm.targetType = 'customers'
    vm.batchForm.customerIdsText = '1'
    const couponCallsBefore = mockedFetchCoupons.mock.calls.length
    await buttonByText(wrapper, '确认发放').trigger('click')
    await flushPromises()
    expect(mockedMessage.warning).toHaveBeenCalledWith('当前状态「draft」，可执行：active、ended')
    expect(mockedFetchCoupons.mock.calls.length).toBeGreaterThan(couponCallsBefore)
  })

  it('发放 403：提示无权限信息', async () => {
    mockedCreateCouponBatch.mockRejectedValueOnce(apiError(403, 'FORBIDDEN', '无权限', {}))
    const wrapper = mountView()
    await flushPromises()
    await buttonByText(wrapper, '新建发放').trigger('click')
    const vm = wrapper.vm as unknown as {
      batchForm: { couponId: number | null; targetType: string; customerIdsText: string }
    }
    vm.batchForm.couponId = 7
    vm.batchForm.targetType = 'customers'
    vm.batchForm.customerIdsText = '1'
    await buttonByText(wrapper, '确认发放').trigger('click')
    await flushPromises()
    expect(mockedMessage.error).toHaveBeenCalledWith('无权限（FORBIDDEN）')
  })

  it('撤回确认：prompt 输入原因后提交幂等撤回并刷新', async () => {
    mockedPrompt.mockResolvedValueOnce({ value: '  活动调整  ' } as never)
    const wrapper = mountView()
    await flushPromises()
    await buttonByText(wrapper, '撤回').trigger('click')
    await flushPromises()
    expect(mockedPrompt).toHaveBeenCalledTimes(1)
    expect(mockedWithdrawCouponBatch).toHaveBeenCalledTimes(1)
    const [batchNo, reason, key] = mockedWithdrawCouponBatch.mock.calls[0]!
    expect(batchNo).toBe('FF202612210001')
    expect(reason).toBe('活动调整')
    expect(key).toMatch(/^coupon-batch-withdraw-/)
    expect(mockedMessage.success).toHaveBeenCalled()
    expect(mockedFetchCouponBatches.mock.calls.length).toBeGreaterThanOrEqual(2)
  })

  it('撤回取消：prompt 取消不调用撤回接口', async () => {
    mockedPrompt.mockRejectedValueOnce(new Error('cancel'))
    const wrapper = mountView()
    await flushPromises()
    await buttonByText(wrapper, '撤回').trigger('click')
    await flushPromises()
    expect(mockedWithdrawCouponBatch).not.toHaveBeenCalled()
  })

  it('撤回 409：提示已撤回状态并刷新列表', async () => {
    mockedPrompt.mockResolvedValueOnce({ value: '重复撤回' } as never)
    mockedWithdrawCouponBatch.mockRejectedValueOnce(
      apiError(409, 'STATE_CONFLICT', '状态冲突', {
        currentStatus: 'withdrawn',
        allowedActions: [],
      }),
    )
    const wrapper = mountView()
    await flushPromises()
    const batchCallsBefore = mockedFetchCouponBatches.mock.calls.length
    await buttonByText(wrapper, '撤回').trigger('click')
    await flushPromises()
    expect(mockedMessage.warning).toHaveBeenCalledWith('当前状态「withdrawn」，可执行：无')
    expect(mockedFetchCouponBatches.mock.calls.length).toBeGreaterThan(batchCallsBefore)
    expect(mockedMessage.success).not.toHaveBeenCalled()
  })

  it('批次列表 403：展示错误码与 request_id，不崩溃且不跳转', async () => {
    mockedFetchCouponBatches.mockRejectedValueOnce(
      apiError(403, 'FORBIDDEN', '无权查看批次', {}),
    )
    const wrapper = mountView()
    await flushPromises()
    const text = wrapper.text()
    expect(text).toContain('无权查看批次')
    expect(text).toContain('FORBIDDEN')
    expect(text).toContain('req-403')
    expect(hoisted.routerReplace).not.toHaveBeenCalled()
  })
})
