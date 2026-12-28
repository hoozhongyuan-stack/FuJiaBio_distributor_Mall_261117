import { flushPromises, mount } from '@vue/test-utils'
import ElementPlus from 'element-plus'
import { createMemoryHistory, createRouter } from 'vue-router'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

import { ApiError } from '@/api/http'
import type { DeliveryTask } from '@/api/types'
import DeliveryTaskListView from './DeliveryTaskListView.vue'

const session = vi.hoisted(() => ({ permissions: [] as string[] }))

const deliveryApi = vi.hoisted(() => ({
  fetchDeliveryTasks: vi.fn(),
  fetchDeliveryTaskDetail: vi.fn(),
  fetchCouriers: vi.fn(),
  assignTask: vi.fn(),
  batchAssignTasks: vi.fn(),
  createTransferRequest: vi.fn(),
  publishTask: vi.fn(),
}))

vi.mock('@/stores/session', () => ({
  hasPermission: (code: string) => session.permissions.includes(code),
  useSession: () => ({ state: { me: { can_view_cost: false } } }),
}))

vi.mock('@/api/delivery', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/api/delivery')>()),
  ...deliveryApi,
}))

function createTestRouter() {
  return createRouter({
    history: createMemoryHistory(),
    routes: [
      { path: '/delivery/tasks', name: 'delivery-tasks', component: DeliveryTaskListView },
      { path: '/delivery/tasks/:taskNo', name: 'delivery-task-detail', component: { template: '<div/>' } },
    ],
  })
}

function task(overrides: Partial<DeliveryTask> = {}): DeliveryTask {
  return {
    task_no: 'RT202612210001',
    order_no: 'XS202612210001',
    status: 'pending_assign',
    warehouse_name: '一号仓',
    customer_company: '测试客户',
    receiver: '',
    receiver_phone: '',
    receiver_address: '',
    delivery_area: null,
    expected_slot: null,
    box_count: 1,
    estimated_weight_kg: null,
    distance_km: null,
    eta_minutes: null,
    receivable_cent: 0,
    courier_id: null,
    courier_name: null,
    courier_phone: null,
    abnormal_reason: null,
    version: 1,
    allowed_actions: ['assign'],
    ...overrides,
  }
}

function paged(items: DeliveryTask[]) {
  return { items, meta: { page: 1, page_size: 20, total: items.length } }
}

async function mountView() {
  const router = createTestRouter()
  await router.push('/delivery/tasks')
  await router.isReady()
  const wrapper = mount(DeliveryTaskListView, {
    global: {
      plugins: [ElementPlus, router],
      // el-select 在 happy-dom 下渲染 options 会递归更新（已知问题），桩掉；
      // 测试直接经 vm 写 batchForm.courierId，不依赖下拉交互。
      stubs: { teleport: true, ElSelect: true, ElOption: true },
    },
  })
  await flushPromises()
  return wrapper
}

/**
 * 直接向组件喂入一批「已选行」——绕过 el-table 在 happy-dom 下难以触发
 * selection-change 的问题，等价于用户跨页勾选了这些行。
 */
async function selectRows(wrapper: Awaited<ReturnType<typeof mountView>>, rows: DeliveryTask[]) {
  const vm = wrapper.vm as unknown as { onSelectionChange: (rows: DeliveryTask[]) => void }
  vm.onSelectionChange(rows)
  await flushPromises()
}

/** 直接设置批量派单的配送员（绕过 el-select 交互）。 */
function setBatchCourier(wrapper: Awaited<ReturnType<typeof mountView>>, courierId: number) {
  const vm = wrapper.vm as unknown as { batchForm: { courierId: number | undefined } }
  vm.batchForm.courierId = courierId
}

beforeEach(() => {
  vi.clearAllMocks()
  session.permissions = ['delivery.view', 'delivery.manage']
  deliveryApi.fetchDeliveryTasks.mockResolvedValue(paged([task(), task({ task_no: 'RT202612210002' })]))
  deliveryApi.fetchCouriers.mockResolvedValue([{ courier_id: 7, name: '王师傅', phone: '13800000000' } as never])
})

afterEach(() => {
  vi.restoreAllMocks()
})

describe('配送任务批量派单（P1-1，组件）', () => {
  it('勾选后出现批量动作条，展示已选行数', async () => {
    const wrapper = await mountView()
    await selectRows(wrapper, [task()])
    expect(wrapper.find('[data-test="batch-bar"]').exists()).toBe(true)
    expect(wrapper.find('[data-test="batch-bar"]').text()).toContain('已选 1 行')
  })

  it('全成功：批量派单成功，结果弹窗展示「成功 N / 失败 0」', async () => {
    deliveryApi.batchAssignTasks.mockResolvedValue({
      total: 2,
      succeeded: [{ task_no: 'RT202612210001' }, { task_no: 'RT202612210002' }],
      failed: [],
    })
    const wrapper = await mountView()
    await selectRows(wrapper, [task(), task({ task_no: 'RT202612210002' })])

    await wrapper.find('[data-test="batch-assign-open"]').trigger('click')
    await flushPromises()
    setBatchCourier(wrapper, 7)
    // 选择配送员（batchForm.courierId）
    await wrapper.find('[data-test="batch-assign-confirm"]').trigger('click')
    await flushPromises()

    expect(deliveryApi.batchAssignTasks).toHaveBeenCalledTimes(1)
    const [taskNos, courierId, key] = deliveryApi.batchAssignTasks.mock.calls[0] ?? []
    expect(taskNos).toEqual(['RT202612210001', 'RT202612210002'])
    expect(courierId).toBe(7)
    expect(typeof key).toBe('string')
    expect(wrapper.find('[data-test="batch-result"]').text()).toContain('成功 2 / 失败 0')
  })

  it('部分成功：结果弹窗展示失败明细条数与原因', async () => {
    deliveryApi.batchAssignTasks.mockResolvedValue({
      total: 2,
      succeeded: [{ task_no: 'RT202612210001' }],
      failed: [
        { task_no: 'RT202612210002', code: 'TASK_NOT_ASSIGNABLE', reason: '任务状态不是待分配' },
      ],
    })
    const wrapper = await mountView()
    await selectRows(wrapper, [task(), task({ task_no: 'RT202612210002' })])

    await wrapper.find('[data-test="batch-assign-open"]').trigger('click')
    await flushPromises()
    setBatchCourier(wrapper, 7)
    await wrapper.find('[data-test="batch-assign-confirm"]').trigger('click')
    await flushPromises()

    expect(wrapper.find('[data-test="batch-result"]').text()).toContain('成功 1 / 失败 1')
    // 断言失败明细条数（1 行）与原因文案出现
    expect(wrapper.text()).toContain('任务状态不是待分配')
    expect(wrapper.text()).toContain('TASK_NOT_ASSIGNABLE')
  })

  it('超 200 条前端拦截：不调用批量接口，提示超限', async () => {
    const rows = Array.from({ length: 201 }, (_, i) => task({ task_no: `RT2026122100${i}` }))
    const wrapper = await mountView()
    await selectRows(wrapper, rows)

    // 超限时「批量派单」按钮被禁用
    expect(wrapper.find('[data-test="batch-assign-open"]').attributes('disabled')).toBeDefined()
    await wrapper.find('[data-test="batch-assign-open"]').trigger('click')
    await flushPromises()

    expect(deliveryApi.batchAssignTasks).not.toHaveBeenCalled()
    // 批量确认弹窗不出现
    expect(wrapper.find('[data-test="batch-assign-confirm"]').exists()).toBe(false)
  })

  it('命中 5xx/锁超时整批中止：走 handleActionError，不展示成部分成功弹窗', async () => {
    deliveryApi.batchAssignTasks.mockRejectedValue(
      new ApiError({ status: 503, code: 'SERVICE_UNAVAILABLE', message: '繁忙，请重试', requestId: 'req-batch-503' }),
    )
    const wrapper = await mountView()
    await selectRows(wrapper, [task()])

    await wrapper.find('[data-test="batch-assign-open"]').trigger('click')
    await flushPromises()
    setBatchCourier(wrapper, 7)
    await wrapper.find('[data-test="batch-assign-confirm"]').trigger('click')
    await flushPromises()

    expect(deliveryApi.batchAssignTasks).toHaveBeenCalledTimes(1)
    // 5xx 整批中止 → 结果弹窗不应出现（不是「成功 N / 失败 M」的业务结果）
    expect(wrapper.find('[data-test="batch-result"]').exists()).toBe(false)
  })
})
