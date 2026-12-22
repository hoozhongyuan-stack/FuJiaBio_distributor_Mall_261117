<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { ElMessage, ElMessageBox } from 'element-plus'

import {
  assignTask,
  createTransferRequest,
  fetchCouriers,
  publishTask,
} from '@/api/delivery'
import {
  cancelOrder,
  confirmOutbound,
  createCancellation,
  fetchOrderDetail,
} from '@/api/endpoints'
import { ApiError, newIdempotencyKey } from '@/api/http'
import { REFUND_AND_CLOSE_ACTION } from '@/api/m4'
import type { Courier, OrderDetail } from '@/api/types'
import AmountCell from '@/components/orders/AmountCell.vue'
import OrderStatusTag from '@/components/orders/OrderStatusTag.vue'
import PrintStatusTag from '@/components/print/PrintStatusTag.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { hasPermission, useSession } from '@/stores/session'
import { canViewCost } from '@/utils/access'
import { describeConflict } from '@/utils/errors'
import type { ConflictInfo } from '@/utils/errors'
import { formatCent } from '@/utils/money'
import {
  channelLabel,
  collectionStatusLabel,
  paymentMethodLabel,
  priceSourceLabel,
  receiptStatusLabel,
  taskStatusLabel,
} from '@/utils/status'

const route = useRoute()
const router = useRouter()
const { state } = useSession()

const skeletonColumns = [
  { span: 220, bar: 72 },
  { span: 180, bar: 64 },
  { span: 160, bar: 58 },
]

const orderNo = computed(() => String(route.params.orderNo ?? ''))
const detail = ref<OrderDetail | null>(null)
const loading = ref(false)
const error = ref<ApiError | null>(null)
const actionLoading = ref(false)
const showPaymentHint = computed(() => {
  const current = detail.value
  if (!current || current.paid_cent !== 0) return false
  if (current.payment_method === 'cod') {
    return (
      current.status !== 'cancelled' &&
      current.status !== 'closed' &&
      current.status !== 'completed' &&
      current.customer_status !== 'cancelled'
    )
  }
  return current.status === 'pending_payment' || current.customer_status === 'pending_payment'
})

/** 最近一次订单维度 409 的顶层状态与动作集（出库 / 取消 / 取消单被拒时由后端给出）。 */
const conflict = ref<ConflictInfo | null>(null)
/**
 * 按钮渲染以接口返回的 `allowed_actions` 为准，前端不本地推断状态机；
 * 订单维度 409 之后以后端顶层 `allowed_actions` 为准（被拒的动作不再渲染）。
 */
const allowed = computed(() => conflict.value?.allowedActions ?? detail.value?.allowed_actions ?? [])
const canCancel = computed(() => hasPermission('order.edit') && allowed.value.includes('cancel'))
const canCreateCancellation = computed(
  () => hasPermission('order.edit') && allowed.value.includes('create_cancellation'),
)
/**
 * 「退款并关单」是否可点：`allowed_actions` 含该动作。
 *
 * M4-09 复评 P1-1：未出库订单发生任何退款后出库与取消都返回 409 并指向本动作。
 */
const canRefundAndClose = computed(
  () => hasPermission('refund.execute') && allowed.value.includes(REFUND_AND_CLOSE_ACTION),
)
const canOutbound = computed(
  () => hasPermission('outbound.confirm') && allowed.value.includes('outbound'),
)
const canPrint = computed(
  () =>
    hasPermission('print.execute') &&
    (allowed.value.includes('confirm_print') || allowed.value.includes('print')),
)
const canAssign = computed(
  () => hasPermission('delivery.manage') && allowed.value.includes('assign'),
)
const canPublish = computed(
  () =>
    hasPermission('delivery.manage') &&
    (allowed.value.includes('publish') || allowed.value.includes('publish_grab')),
)
const canTransfer = computed(
  () =>
    hasPermission('delivery.manage') && detail.value?.delivery?.can_force_transfer === true,
)
const showCost = computed(() => canViewCost(state.me?.can_view_cost, hasPermission('cost.view')))

const assignVisible = ref(false)
const transferVisible = ref(false)
const cancelCreateVisible = ref(false)
const couriers = ref<Courier[]>([])
const dialogForm = reactive({
  courierId: undefined as number | undefined,
  reason: '',
  collectedHandling: 'none' as 'none' | 'refund_to_customer' | 'keep',
})

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  try {
    detail.value = await fetchOrderDetail(orderNo.value)
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) {
        await router.replace({
          name: 'forbidden',
          query: caught.requestId ? { request_id: caught.requestId } : {},
        })
        return
      }
      error.value = caught
      detail.value = null
    } else {
      throw caught
    }
  } finally {
    loading.value = false
  }
}

/**
 * 409：只读顶层 `current_status` + `allowed_actions`，提示后刷新（不整页报错）。
 *
 * `orderDimension` 为真时把顶层动作集作为渲染依据（订单动作被拒后不再给无效入口）。
 */
async function handleConflict(caught: ApiError, orderDimension = true): Promise<void> {
  const info = describeConflict(caught)
  if (orderDimension) conflict.value = info
  ElMessage.warning(`${info?.message ?? '状态已变更'}，已重新加载`)
  await load()
}

async function onCancel(): Promise<void> {
  let reason = ''
  try {
    const result = await ElMessageBox.prompt('请填写取消原因（客户可见）', '取消订单', {
      inputPlaceholder: '例如：客户改单',
      inputValidator: (value: string) => (value.trim() ? true : '取消原因不能为空'),
    })
    reason = result.value.trim()
  } catch {
    return
  }
  try {
    detail.value = await cancelOrder(orderNo.value, reason, newIdempotencyKey('admin-cancel'))
    conflict.value = null
    ElMessage.success('订单已取消')
  } catch (caught) {
    if (caught instanceof ApiError && caught.status === 409) {
      await handleConflict(caught)
      return
    }
    if (caught instanceof ApiError) {
      ElMessage.error(`${caught.message}（${caught.code}）`)
      return
    }
    throw caught
  }
}

async function handleActionError(
  caught: unknown,
  fallback: string,
  orderDimension = false,
): Promise<void> {
  if (caught instanceof ApiError) {
    if (caught.status === 409) {
      await handleConflict(caught, orderDimension)
      return
    }
    if (caught.status === 422) {
      const reason = caught.details[0]?.reason ?? caught.message
      ElMessage.error(`${reason}（${caught.code}）`)
      return
    }
    ElMessage.error(`${caught.message}（${caught.code}）`)
    return
  }
  ElMessage.error(fallback)
}

/** 「退款并关单」在售后页收口：带订单号与动作上下文跳过去。 */
function openRefundAndClose(): void {
  void router.push({
    name: 'aftersales',
    query: { order_no: orderNo.value, action: REFUND_AND_CLOSE_ACTION },
  })
}

function openPrint(): void {
  void router.push({ name: 'print-workbench', query: { order_no: orderNo.value } })
}

async function onOutbound(): Promise<void> {
  try {
    await ElMessageBox.confirm(
      `确认出库订单 ${orderNo.value}？将扣减库存并生成唯一销售出库单。`,
      '确认出库',
      { type: 'warning' },
    )
  } catch {
    return
  }
  actionLoading.value = true
  try {
    await confirmOutbound(orderNo.value, newIdempotencyKey('admin-outbound'))
    conflict.value = null
    ElMessage.success('已确认出库')
    await load()
  } catch (caught) {
    await handleActionError(caught, '确认出库失败', true)
  } finally {
    actionLoading.value = false
  }
}

async function loadCouriers(): Promise<void> {
  try {
    couriers.value = await fetchCouriers('active')
  } catch (caught) {
    if (caught instanceof ApiError && caught.status === 403) {
      couriers.value = []
      return
    }
    throw caught
  }
}

async function openAssign(): Promise<void> {
  dialogForm.courierId = undefined
  await loadCouriers()
  assignVisible.value = true
}

async function openTransfer(): Promise<void> {
  dialogForm.courierId = undefined
  dialogForm.reason = ''
  await loadCouriers()
  transferVisible.value = true
}

async function onPublish(): Promise<void> {
  const taskNo = detail.value?.delivery?.task_no
  if (!taskNo) return
  actionLoading.value = true
  try {
    await publishTask(taskNo, newIdempotencyKey('admin-task-publish'))
    ElMessage.success('已发布抢单')
    await load()
  } catch (caught) {
    await handleActionError(caught, '发布抢单失败')
  } finally {
    actionLoading.value = false
  }
}

async function submitAssign(): Promise<void> {
  const taskNo = detail.value?.delivery?.task_no
  if (!taskNo) return
  if (!dialogForm.courierId) {
    ElMessage.warning('请选择配送员')
    return
  }
  actionLoading.value = true
  try {
    await assignTask(taskNo, dialogForm.courierId, newIdempotencyKey('admin-task-assign'))
    ElMessage.success('派单成功')
    assignVisible.value = false
    await load()
  } catch (caught) {
    await handleActionError(caught, '派单失败')
  } finally {
    actionLoading.value = false
  }
}

async function submitTransfer(): Promise<void> {
  const taskNo = detail.value?.delivery?.task_no
  if (!taskNo) return
  if (!dialogForm.courierId) {
    ElMessage.warning('请选择接收配送员')
    return
  }
  if (!dialogForm.reason.trim()) {
    ElMessage.warning('请填写强制转单原因')
    return
  }
  actionLoading.value = true
  try {
    await createTransferRequest(
      taskNo,
      dialogForm.courierId,
      dialogForm.reason.trim(),
      true,
      newIdempotencyKey('admin-task-transfer'),
    )
    ElMessage.success('强制转单已生效')
    transferVisible.value = false
    await load()
  } catch (caught) {
    await handleActionError(caught, '强制转单失败')
  } finally {
    actionLoading.value = false
  }
}

function openCreateCancellation(): void {
  dialogForm.reason = ''
  dialogForm.collectedHandling = 'none'
  cancelCreateVisible.value = true
}

async function submitCreateCancellation(): Promise<void> {
  if (!detail.value) return
  if (!dialogForm.reason.trim()) {
    ElMessage.warning('请填写取消原因')
    return
  }
  const items = detail.value.items
    .filter((item) => typeof item.order_item_id === 'number')
    .map((item) => ({ order_item_id: item.order_item_id as number, qty: item.qty }))
  if (items.length === 0) {
    ElMessage.warning('订单明细缺少行 id，无法创建取消单')
    return
  }
  actionLoading.value = true
  try {
    await createCancellation(
      orderNo.value,
      {
        reason: dialogForm.reason.trim(),
        items,
        collected_handling: dialogForm.collectedHandling,
      },
      newIdempotencyKey('admin-cancellation'),
    )
    ElMessage.success('取消单与退货入库单已创建（订单主状态不变，待仓库验收）')
    conflict.value = null
    cancelCreateVisible.value = false
    await load()
  } catch (caught) {
    await handleActionError(caught, '创建取消单失败', true)
  } finally {
    actionLoading.value = false
  }
}

function formatTime(value: string | null | undefined): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}

function slotLabel(slot: string | null): string {
  if (slot === 'am') return '上午'
  if (slot === 'pm') return '下午'
  return '不限'
}

onMounted(load)
</script>

<template>
  <div class="order-detail">
    <div class="page-head">
      <div>
        <h1 class="page-title">订单详情</h1>
        <p class="page-desc">订单概要、履约、商品明细、收款与状态时间线（只读派生 + 动作入口）</p>
      </div>
    </div>

    <div class="toolbar">
      <el-button link type="primary" @click="router.back()">返回列表</el-button>
      <span class="order-no mono">{{ orderNo }}</span>
    </div>

    <el-card v-if="loading" shadow="never">
      <TableSkeleton :rows="12" :columns="skeletonColumns" />
    </el-card>

    <el-empty v-else-if="error">
      <template #description>
        <p>内容没加载出来</p>
        <p class="el-empty__desc">
          {{ error.message }}（{{ error.code }}）
          <span v-if="error.requestId"> · request_id：{{ error.requestId }}</span>
        </p>
      </template>
      <el-button type="primary" @click="load">重新加载</el-button>
    </el-empty>

    <template v-else-if="detail">
      <el-card shadow="never" class="card">
        <template #header>
          <div class="card-header">
            <span>订单概要</span>
            <span class="tags">
              <OrderStatusTag :status="detail.status" />
              <OrderStatusTag :status="detail.customer_status" kind="customer" />
            </span>
          </div>
        </template>
        <el-descriptions :column="3" border>
          <el-descriptions-item label="渠道">{{ channelLabel(detail.channel) }}</el-descriptions-item>
          <el-descriptions-item label="支付方式">
            {{ paymentMethodLabel(detail.payment_method) }}
          </el-descriptions-item>
          <el-descriptions-item label="仓库 id">{{ detail.warehouse_id }}</el-descriptions-item>
          <el-descriptions-item label="收货人">{{ detail.receiver.name || '—' }}</el-descriptions-item>
          <el-descriptions-item label="联系电话">{{ detail.receiver.phone || '—' }}</el-descriptions-item>
          <el-descriptions-item label="期望时段">
            {{ slotLabel(detail.expected_slot) }}
          </el-descriptions-item>
          <el-descriptions-item label="收货地址" :span="3">
            {{ detail.receiver.address || '—' }}
          </el-descriptions-item>
          <el-descriptions-item label="支付截止" :span="2">
            {{ formatTime(detail.pay_deadline_at) }}
          </el-descriptions-item>
          <el-descriptions-item label="版本">{{ detail.version }}</el-descriptions-item>
        </el-descriptions>

      </el-card>

      <el-card shadow="never" class="card">
        <template #header>
          <div class="card-header">
            <span>履约</span>
            <span class="hint">只读派生 + 操作入口（由后端 allowed_actions 决定）</span>
          </div>
        </template>

        <el-descriptions :column="3" border>
          <el-descriptions-item label="送货单号">
            {{ detail.documents?.note_no ?? '尚未生成送货单' }}
          </el-descriptions-item>
          <el-descriptions-item label="版次">
            {{ detail.documents?.version_no ? `V${detail.documents.version_no}` : '—' }}
          </el-descriptions-item>
          <el-descriptions-item label="打印状态">
            <PrintStatusTag :status="detail.documents?.print_status ?? null" />
          </el-descriptions-item>
          <el-descriptions-item label="回单状态">
            {{ detail.documents?.receipt_status ? receiptStatusLabel(detail.documents.receipt_status) : '—' }}
          </el-descriptions-item>
          <el-descriptions-item label="代收状态">
            {{ detail.documents?.collection_status ? collectionStatusLabel(detail.documents.collection_status) : '—' }}
          </el-descriptions-item>
          <el-descriptions-item label="配送任务">
            <template v-if="detail.delivery">
              {{ detail.delivery.task_no }}（{{ taskStatusLabel(detail.delivery.task_status) }}）
            </template>
            <span v-else>待出库</span>
          </el-descriptions-item>
          <el-descriptions-item label="配送员">
            <template v-if="detail.delivery?.courier_name">
              {{ detail.delivery.courier_name }} {{ detail.delivery.courier_phone ?? '' }}
            </template>
            <span v-else>—</span>
          </el-descriptions-item>
          <el-descriptions-item label="签收时间">
            {{ formatTime(detail.delivery?.signed_at) }}
          </el-descriptions-item>
          <el-descriptions-item label="成本/费用">
            <template v-if="showCost">成本字段按成本双条件可见（出库单/签收明细见对应单据）</template>
            <span v-else class="hint">无成本查看权限</span>
          </el-descriptions-item>
          <el-descriptions-item v-if="detail.after_sale_deadline_at" label="售后截止日" :span="3">
            {{ formatTime(detail.after_sale_deadline_at) }}
            <el-button link type="info" size="small" disabled>申请售后（即将开放）</el-button>
          </el-descriptions-item>
        </el-descriptions>

        <div class="actions">
          <el-button v-if="canPrint" type="primary" plain @click="openPrint">打印（跳打印工作台）</el-button>
          <el-button v-if="canOutbound" type="primary" :loading="actionLoading" @click="onOutbound">
            确认出库
          </el-button>
          <el-button v-if="canAssign" type="primary" plain @click="openAssign">指定配送员</el-button>
          <el-button v-if="canPublish" type="primary" plain :loading="actionLoading" @click="onPublish">
            发布抢单
          </el-button>
          <el-button v-if="canTransfer" type="warning" plain @click="openTransfer">强制转单</el-button>
          <el-button v-if="canCancel" type="danger" plain @click="onCancel">取消订单</el-button>
          <el-button
            v-if="canRefundAndClose"
            type="warning"
            plain
            data-test="refund-and-close"
            @click="openRefundAndClose"
          >
            退款并关单
          </el-button>
          <el-button
            v-if="canCreateCancellation"
            type="danger"
            plain
            @click="openCreateCancellation"
          >
            取消并退货入库
          </el-button>
          <span class="hint">
            动作按后端 allowed_actions 渲染：未出库且未收款才可「取消订单」，已出库只走「取消并退货入库」；
            未出库订单发生任何退款后出库与取消都会被拒绝，只能用「退款并关单」收口。
          </span>
        </div>
      </el-card>

      <el-card shadow="never" class="card">
        <template #header><span>商品明细</span></template>
        <el-table :data="detail.items" size="small">
          <el-table-column prop="product_name" label="商品" min-width="150" />
          <el-table-column prop="spec_text" label="规格" width="120" />
          <el-table-column prop="unit_name" label="单位" width="80" />
          <el-table-column prop="factor_to_base" label="换算率" width="90" align="right" />
          <el-table-column prop="qty" label="数量" width="80" align="right" />
          <el-table-column label="成交单价" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.unit_price_cent" /></template>
          </el-table-column>
          <el-table-column label="价格来源" width="120">
            <template #default="{ row }">{{ priceSourceLabel(row.price_source) }}</template>
          </el-table-column>
          <el-table-column label="行金额" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.line_amount_cent" /></template>
          </el-table-column>
          <el-table-column label="优惠分摊" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.discount_share_cent" /></template>
          </el-table-column>
          <el-table-column label="行净额" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.net_amount_cent" /></template>
          </el-table-column>
        </el-table>
      </el-card>

      <el-card shadow="never" class="card">
        <template #header><span>优惠明细</span></template>
        <el-table v-if="detail.coupons.length> 0" :data="detail.coupons" size="small">
          <el-table-column prop="sort_no" label="抵扣顺序" width="100" align="right" />
          <el-table-column prop="name" label="券名称" min-width="160" />
          <el-table-column label="面额" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.face_cent" /></template>
          </el-table-column>
          <el-table-column label="抵扣额" width="110" align="right">
            <template #default="{ row }"><AmountCell :cent="row.discount_cent" /></template>
          </el-table-column>
          <el-table-column label="状态" width="100">
            <template #default>
              <el-tag size="small" type="success" disable-transitions>已核销</el-tag>
            </template>
          </el-table-column>
        </el-table>
        <el-empty v-else class="el-empty--inline" description="本单未使用优惠券" />
        <div class="totals">
          <span>商品合计 <AmountCell :cent="detail.goods_amount_cent" /></span>
          <span>优惠合计 <AmountCell :cent="detail.discount_cent" /></span>
          <span>应付 <strong>{{ formatCent(detail.payable_cent) }}</strong></span>
        </div>
      </el-card>

      <el-card shadow="never" class="card">
        <template #header><span>收款</span></template>
        <el-descriptions :column="3" border>
          <el-descriptions-item label="支付方式">
            {{ paymentMethodLabel(detail.payment_method) }}
          </el-descriptions-item>
          <el-descriptions-item label="实付">
            <AmountCell :cent="detail.paid_cent" />
          </el-descriptions-item>
          <el-descriptions-item label="退款（M4）">
            <AmountCell :cent="detail.refunded_cent" />
          </el-descriptions-item>
        </el-descriptions>
        <p v-if="showPaymentHint" class="hint">
          {{ detail.payment_method === 'cod' ? '货到付款：签收时代收' : '尚未发起支付' }}
        </p>
      </el-card>

      <el-card shadow="never" class="card">
        <template #header><span>状态时间线（倒序）</span></template>
        <el-empty v-if="detail.timeline.length === 0" class="el-empty--inline" description="暂无状态流水" />
        <el-timeline v-else>
          <el-timeline-item
            v-for="(entry, index) in detail.timeline"
            :key="`${entry.at}-${index}`"
            :timestamp="formatTime(entry.at)"
            placement="top"
          >
            <div class="timeline-entry">
              <strong>{{ entry.event }}</strong>
              <span class="hint">{{ entry.operator ?? '系统' }}</span>
              <el-tag size="small" type="info" disable-transitions>{{ entry.result }}</el-tag>
            </div>
          </el-timeline-item>
        </el-timeline>
      </el-card>
    </template>

    <el-dialog v-model="assignVisible" title="指定配送员" width="440px">
      <el-form label-width="90px">
        <el-form-item label="配送员" required>
          <el-select v-model="dialogForm.courierId" placeholder="选择在用配送员" style="width: 100%">
            <el-option
              v-for="item in couriers"
              :key="item.courier_id"
              :label="`${item.name}（${item.phone}）`"
              :value="item.courier_id"
            />
          </el-select>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="assignVisible = false">取消</el-button>
        <el-button type="primary" :loading="actionLoading" @click="submitAssign">确认派单</el-button>
      </template>
    </el-dialog>

    <el-dialog v-model="transferVisible" title="强制转单" width="480px">
      <el-form label-width="100px">
        <el-form-item label="接收配送员" required>
          <el-select v-model="dialogForm.courierId" placeholder="选择在用配送员" style="width: 100%">
            <el-option
              v-for="item in couriers"
              :key="item.courier_id"
              :label="`${item.name}（${item.phone}）`"
              :value="item.courier_id"
            />
          </el-select>
        </el-form-item>
        <el-form-item label="原因" required>
          <el-input
            v-model="dialogForm.reason"
            type="textarea"
            :rows="3"
            maxlength="200"
            show-word-limit
          />
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="transferVisible = false">取消</el-button>
        <el-button type="primary" :loading="actionLoading" @click="submitTransfer">确认强制转单</el-button>
      </template>
    </el-dialog>

    <el-dialog v-model="cancelCreateVisible" title="取消并退货入库" width="500px">
      <el-alert
        type="info"
        :closable="false"
        show-icon
        title="仅创建取消单与退货入库单，不改订单主状态、不动库存；仓库验收后才置 closed 并回补库存。"
        class="dialog-alert"
      />
      <el-form label-width="110px">
        <el-form-item label="取消原因" required>
          <el-input
            v-model="dialogForm.reason"
            type="textarea"
            :rows="3"
            maxlength="200"
            show-word-limit
          />
        </el-form-item>
        <el-form-item label="已代收处置">
          <el-select v-model="dialogForm.collectedHandling" style="width: 100%">
            <el-option label="无代收" value="none" />
            <el-option label="退款给客户" value="refund_to_customer" />
            <el-option label="保留" value="keep" />
          </el-select>
        </el-form-item>
      </el-form>
      <template #footer>
        <el-button @click="cancelCreateVisible = false">取消</el-button>
        <el-button type="danger" :loading="actionLoading" @click="submitCreateCancellation">
          确认创建取消单
        </el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.order-detail {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.toolbar {
  display: flex;
  gap: 12px;
  align-items: center;
}

.order-no {
  color: var(--color-text-primary);
  font-family: var(--font-family-mono);
  font-size: var(--font-mono-size);
  font-weight: 600;
}

.totals strong {
  color: var(--color-text-primary);
  font-size: var(--font-money-size);
  font-weight: var(--font-money-weight);
  line-height: var(--font-money-line-height);
}

.card-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.tags {
  display: inline-flex;
  gap: 6px;
}

.error-body {
  display: flex;
  gap: 12px;
  font-size: var(--font-caption-size);
}

.actions {
  display: flex;
  gap: 12px;
  align-items: center;
  margin-top: 12px;
}

.totals {
  display: flex;
  gap: 24px;
  justify-content: flex-end;
  margin-top: 12px;
  font-size: 13px;
}

.timeline-entry {
  display: flex;
  gap: 8px;
  align-items: center;
}

.dialog-alert {
  margin-bottom: 12px;
}

.hint {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}
</style>
