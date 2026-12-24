<script setup lang="ts">
/** 配送任务详情；S14 口径维持现状：转单记录只在本页查看，不做独立页。 */
import { computed, onMounted, reactive, ref } from 'vue'
import { useRoute, useRouter } from 'vue-router'
import { ElMessage, ElMessageBox } from 'element-plus'

import {
  assignTask,
  createTransferRequest,
  fetchCouriers,
  fetchDeliveryTaskDetail,
  publishTask,
  rejectTask,
  unpublishTask,
} from '@/api/delivery'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type { Courier, DeliveryTaskDetail } from '@/api/types'
import CourierCell from '@/components/delivery/CourierCell.vue'
import TaskStatusTag from '@/components/delivery/TaskStatusTag.vue'
import PrintStatusTag from '@/components/print/PrintStatusTag.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { hasPermission, useSession } from '@/stores/session'
import { formatCent } from '@/utils/money'
import {
  collectionStatusLabel,
  expectedSlotLabel,
  initiatedByLabel,
  payChannelLabel,
  receiptStatusLabel,
  transferStatusLabel,
} from '@/utils/status'
import {
  canForceTransfer,
  describeTaskDetailError,
  missingPagesLabel,
} from './taskDetail'
import { showTaskFee, taskHistoryEmptyText } from './taskList'

const route = useRoute()
const router = useRouter()
const { state } = useSession()

const skeletonColumns = [
  { span: 220, bar: 72 },
  { span: 180, bar: 64 },
  { span: 160, bar: 58 },
]

const taskNo = computed(() => String(route.params.taskNo ?? ''))
const detail = ref<DeliveryTaskDetail | null>(null)
const loading = ref(false)
const error = ref<ApiError | null>(null)
const forbiddenText = ref('')

const canManage = computed(() => hasPermission('delivery.manage'))
const showFee = computed(() => showTaskFee(state.me?.can_view_cost, hasPermission('cost.view')))
const allowed = computed(() => detail.value?.allowed_actions ?? [])

const assignVisible = ref(false)
const transferVisible = ref(false)
const rejectVisible = ref(false)
const submitting = ref(false)
const couriers = ref<Courier[]>([])
const dialogForm = reactive({
  courierId: undefined as number | undefined,
  reason: '',
  action: 'retry' as 'retry' | 'return',
})

function formatTime(value: string | null | undefined): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbiddenText.value = ''
  try {
    detail.value = await fetchDeliveryTaskDetail(taskNo.value)
  } catch (caught) {
    const failure = describeTaskDetailError(caught)
    if (failure.kind === 'forbidden') {
      forbiddenText.value = failure.message
      detail.value = null
      return
    }
    if (caught instanceof ApiError) {
      error.value = caught
      detail.value = null
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

async function handleActionError(caught: unknown, fallback: string): Promise<void> {
  const failure = describeTaskDetailError(caught)
  if (failure.kind === 'conflict') {
    ElMessage.warning(`${failure.message}，已刷新`)
    await load()
    return
  }
  if (failure.kind === 'error' && failure.message === '请求失败，请稍后重试') {
    ElMessage.error(fallback)
    return
  }
  ElMessage.error(failure.message)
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

function openReject(): void {
  dialogForm.reason = ''
  dialogForm.action = 'retry'
  rejectVisible.value = true
}

async function onPublish(): Promise<void> {
  if (!detail.value) return
  try {
    await publishTask(detail.value.task_no, newIdempotencyKey('task-publish'))
    ElMessage.success('已发布抢单')
    await load()
  } catch (caught) {
    await handleActionError(caught, '发布抢单失败')
  }
}

async function onUnpublish(): Promise<void> {
  if (!detail.value) return
  let reason = ''
  try {
    const result = await ElMessageBox.prompt('请填写撤销发布原因', '撤销发布', {
      inputPlaceholder: '例如：改派固定配送员',
      inputValidator: (value: string) => (value.trim() ? true : '原因不能为空'),
    })
    reason = result.value.trim()
  } catch {
    return
  }
  try {
    await unpublishTask(detail.value.task_no, reason, newIdempotencyKey('task-unpublish'))
    ElMessage.success('已撤销发布')
    await load()
  } catch (caught) {
    await handleActionError(caught, '撤销发布失败')
  }
}

async function submitAssign(): Promise<void> {
  if (!detail.value) return
  if (!dialogForm.courierId) {
    ElMessage.warning('请选择配送员')
    return
  }
  submitting.value = true
  try {
    await assignTask(detail.value.task_no, dialogForm.courierId, newIdempotencyKey('task-assign'))
    ElMessage.success('派单成功')
    assignVisible.value = false
    await load()
  } catch (caught) {
    await handleActionError(caught, '派单失败')
  } finally {
    submitting.value = false
  }
}

async function submitTransfer(): Promise<void> {
  if (!detail.value) return
  if (!dialogForm.courierId) {
    ElMessage.warning('请选择接收配送员')
    return
  }
  if (!dialogForm.reason.trim()) {
    ElMessage.warning('请填写强制转单原因')
    return
  }
  submitting.value = true
  try {
    await createTransferRequest(
      detail.value.task_no,
      dialogForm.courierId,
      dialogForm.reason.trim(),
      true,
      newIdempotencyKey('task-transfer'),
    )
    ElMessage.success('强制转单已生效')
    transferVisible.value = false
    await load()
  } catch (caught) {
    await handleActionError(caught, '强制转单失败')
  } finally {
    submitting.value = false
  }
}

async function submitReject(): Promise<void> {
  if (!detail.value) return
  if (!dialogForm.reason.trim()) {
    ElMessage.warning('请填写异常/拒收原因')
    return
  }
  submitting.value = true
  try {
    await rejectTask(
      detail.value.task_no,
      dialogForm.reason.trim(),
      dialogForm.action,
      newIdempotencyKey('task-reject'),
    )
    ElMessage.success(dialogForm.action === 'retry' ? '已登记异常并重派' : '已登记整单拒收退回')
    rejectVisible.value = false
    await load()
  } catch (caught) {
    await handleActionError(caught, '登记异常失败')
  } finally {
    submitting.value = false
  }
}

function openOrder(): void {
  if (!detail.value) return
  void router.push({ name: 'order-detail', params: { orderNo: detail.value.order_no } })
}

async function copyRequestId(requestId: string): Promise<void> {
  try {
    await navigator.clipboard.writeText(requestId)
    ElMessage.success('request_id 已复制')
  } catch {
    ElMessage.warning(`复制失败，请手工记录：${requestId}`)
  }
}

onMounted(load)
</script>

<template>
  <div class="task-detail">
    <div class="page-head">
      <div>
        <h1 class="page-title">配送任务详情</h1>
        <p class="page-desc">任务概要、三轴角标、签收明细与交接历史（动作由后端 allowed_actions 决定）</p>
      </div>
    </div>

    <div class="toolbar">
      <el-button link type="primary" @click="router.back()">返回列表</el-button>
      <span class="task-no mono">{{ taskNo }}</span>
      <span class="spacer" />
      <el-button v-if="detail" link type="primary" @click="openOrder">查看订单</el-button>
    </div>

    <el-card v-if="loading" shadow="never">
      <TableSkeleton :rows="12" :columns="skeletonColumns" />
    </el-card>

    <el-empty v-else-if="forbiddenText">
      <template #description>
        <p>这单不属于你的配送任务</p>
        <p class="el-empty__desc">转单完成后由新配送员负责，可在工作台查看自己的任务</p>
      </template>
      <el-button type="primary" @click="router.push('/dashboard')">回到工作台</el-button>
    </el-empty>

    <el-empty v-else-if="error">
      <template #description>
        <p>内容没加载出来</p>
        <p class="el-empty__desc">
          {{ error.message }}（{{ error.code }}）
          <span v-if="error.requestId"> · request_id：{{ error.requestId }}</span>
        </p>
        <p v-if="error.requestId" class="request-id-actions">
          <el-button link type="primary" size="small" @click="copyRequestId(error.requestId)">
            复制 request_id
          </el-button>
        </p>
      </template>
      <el-button type="primary" @click="load">重新加载</el-button>
    </el-empty>

    <template v-else-if="detail">
      <el-card shadow="never">
        <template #header>
          <div class="card-header">
            <span>任务概要</span>
            <TaskStatusTag :status="detail.status" />
          </div>
        </template>
        <el-descriptions :column="3" border>
          <el-descriptions-item label="任务号">{{ detail.task_no }}</el-descriptions-item>
          <el-descriptions-item label="订单号">{{ detail.order_no }}</el-descriptions-item>
          <el-descriptions-item label="仓库">{{ detail.warehouse_name }}</el-descriptions-item>
          <el-descriptions-item label="客户公司">{{ detail.customer_company }}</el-descriptions-item>
          <el-descriptions-item label="收货人">{{ detail.receiver }}</el-descriptions-item>
          <el-descriptions-item label="联系电话">{{ detail.receiver_phone }}</el-descriptions-item>
          <el-descriptions-item label="收货地址" :span="2">{{ detail.receiver_address }}</el-descriptions-item>
          <el-descriptions-item label="配送区域">{{ detail.delivery_area ?? '—' }}</el-descriptions-item>
          <el-descriptions-item label="期望时段">{{ expectedSlotLabel(detail.expected_slot) }}</el-descriptions-item>
          <el-descriptions-item label="件数/箱数">{{ detail.box_count }}</el-descriptions-item>
          <el-descriptions-item label="估重（kg）">
            {{ detail.estimated_weight_kg === null ? '暂无' : detail.estimated_weight_kg }}
          </el-descriptions-item>
          <el-descriptions-item label="应收（COD）">{{ formatCent(detail.receivable_cent) }}</el-descriptions-item>
          <el-descriptions-item v-if="showFee" label="预估配送费">
            {{ detail.estimated_delivery_fee_cent === undefined ? '—' : formatCent(detail.estimated_delivery_fee_cent) }}
          </el-descriptions-item>
          <el-descriptions-item v-if="showFee" label="实计配送费">
            {{ detail.delivery_fee_cent === undefined ? '—' : formatCent(detail.delivery_fee_cent) }}
          </el-descriptions-item>
          <el-descriptions-item label="当前责任人">
            <CourierCell :name="detail.courier_name" :phone="detail.courier_phone" />
          </el-descriptions-item>
          <el-descriptions-item label="发布时间">{{ formatTime(detail.grab_published_at) }}</el-descriptions-item>
          <el-descriptions-item label="开始配送时间">{{ formatTime(detail.started_at) }}</el-descriptions-item>
          <el-descriptions-item label="签收时间">{{ formatTime(detail.signed_at) }}</el-descriptions-item>
          <el-descriptions-item label="回收抵扣">{{ formatCent(detail.recovery_cent ?? 0) }}</el-descriptions-item>
          <el-descriptions-item label="已代收">{{ formatCent(detail.collected_cent ?? 0) }}</el-descriptions-item>
          <el-descriptions-item label="异常原因" :span="3">
            {{ detail.abnormal_reason ?? '—' }}
          </el-descriptions-item>
        </el-descriptions>

        <div class="actions">
          <el-button
            v-if="canManage && allowed.includes('publish')"
            type="primary"
            @click="onPublish"
          >
            发布抢单
          </el-button>
          <el-button
            v-if="canManage && allowed.includes('unpublish')"
            type="warning"
            plain
            @click="onUnpublish"
          >
            撤销发布
          </el-button>
          <el-button
            v-if="canManage && allowed.includes('assign')"
            type="primary"
            @click="openAssign"
          >
            派单
          </el-button>
          <el-button
            v-if="canManage && canForceTransfer(detail)"
            type="warning"
            plain
            @click="openTransfer"
          >
            强制转单
          </el-button>
          <el-button
            v-if="canManage && allowed.includes('reject')"
            type="danger"
            plain
            @click="openReject"
          >
            登记异常/拒收
          </el-button>
          <span class="hint">按钮由后端 allowed_actions 决定；409 时按顶层状态刷新。</span>
        </div>
      </el-card>

      <el-card shadow="never">
        <template #header>
          <div class="card-header">
            <span>三轴角标（只读）</span>
            <span class="hint">打印 / 回单 / 代收独立，不改订单主状态</span>
          </div>
        </template>
        <el-descriptions :column="3" border>
          <el-descriptions-item label="打印状态">
            <PrintStatusTag :status="detail.documents.print_status" />
            <span v-if="detail.documents.version_no" class="hint inline">
              版次 V{{ detail.documents.version_no }}
            </span>
          </el-descriptions-item>
          <el-descriptions-item label="补打次数">
            {{ detail.documents.reprint_count }}
          </el-descriptions-item>
          <el-descriptions-item label="送货单号">
            {{ detail.documents.note_no ?? '—' }}
          </el-descriptions-item>
          <el-descriptions-item label="回单状态">
            {{ detail.documents.receipt_status ? receiptStatusLabel(detail.documents.receipt_status) : '—' }}
          </el-descriptions-item>
          <el-descriptions-item label="回单应交/已收">
            <template v-if="detail.documents.receipt_expected_pages !== null">
              每联 {{ detail.documents.receipt_expected_pages }} 页 · 财务联
              {{ detail.documents.receipt_finance_received_pages ?? 0 }} 页 · 回单联
              {{ detail.documents.receipt_returned_received_pages ?? 0 }} 页
            </template>
            <span v-else>—</span>
          </el-descriptions-item>
          <el-descriptions-item label="缺联">
            {{ missingPagesLabel(detail.documents.receipt_missing) }}
          </el-descriptions-item>
          <el-descriptions-item label="代收状态">
            {{ detail.documents.collection_status ? collectionStatusLabel(detail.documents.collection_status) : '—' }}
          </el-descriptions-item>
          <el-descriptions-item label="代收应收/已交">
            <template v-if="detail.documents.collection_receivable_cent !== null">
              {{ formatCent(detail.documents.collection_receivable_cent ?? 0) }} /
              {{ formatCent(detail.documents.collection_confirmed_cent ?? 0) }}
            </template>
            <span v-else>—</span>
          </el-descriptions-item>
          <el-descriptions-item label="待上交">
            {{ detail.documents.collection_outstanding_cent === null ? '—' : formatCent(detail.documents.collection_outstanding_cent ?? 0) }}
          </el-descriptions-item>
        </el-descriptions>
        <p class="hint recycle-hint">
          纸单回收提示：财务联与回单联随货带回，签收后由财务在「纸质回单」页登记交回；客户联不计应交。
        </p>
      </el-card>

      <el-card shadow="never">
        <template #header>
          <div class="card-header">
            <span>签收明细</span>
            <span v-if="detail.sign" class="hint">
              签收人 {{ detail.sign.signer_name }} · {{ formatTime(detail.sign.signed_at) }}
            </span>
          </div>
        </template>
        <el-empty v-if="!detail.sign" class="el-empty--inline" description="尚未签收" />
        <template v-else>
          <el-descriptions :column="3" border>
            <el-descriptions-item label="签收人">{{ detail.sign.signer_name }}</el-descriptions-item>
            <el-descriptions-item label="支付渠道">{{ payChannelLabel(detail.sign.pay_channel) }}</el-descriptions-item>
            <el-descriptions-item label="实收金额">
              {{ formatCent(detail.sign.actual_collected_cent) }}
            </el-descriptions-item>
            <el-descriptions-item label="回收抵扣">
              {{ formatCent(detail.recovery_cent ?? 0) }}
            </el-descriptions-item>
            <el-descriptions-item label="凭证文件 id">
              {{ detail.sign.proof_file_id ?? '—' }}
            </el-descriptions-item>
            <el-descriptions-item v-if="showFee" label="计费配送费">
              {{ detail.delivery_fee_cent === undefined ? '—' : formatCent(detail.delivery_fee_cent) }}
            </el-descriptions-item>
          </el-descriptions>
          <el-table :data="detail.sign.items" size="small" class="inner-table">
            <el-table-column prop="order_item_id" label="订单行 id" width="120" />
            <el-table-column prop="qty_received" label="实收数量" width="120" align="right" />
          </el-table>
          <el-table
 v-if="detail.sign.recovery_items.length> 0"
 :data="detail.sign.recovery_items"
 size="small"
 class="inner-table">
            <el-table-column prop="product_name" label="回收商品" min-width="140" />
            <el-table-column label="回收单价" width="120" align="right">
              <template #default="{ row }">{{ formatCent(row.unit_price_cent) }}</template>
            </el-table-column>
            <el-table-column prop="qty" label="数量" width="90" align="right" />
            <el-table-column label="金额" width="120" align="right">
              <template #default="{ row }">{{ formatCent(row.amount_cent) }}</template>
            </el-table-column>
          </el-table>
        </template>
      </el-card>

      <el-card shadow="never">
        <template #header><span>交接历史</span></template>
        <el-empty
          v-if="detail.transfers.length === 0"
          class="el-empty--inline"
          :description="taskHistoryEmptyText()"
        />
        <el-table v-else :data="detail.transfers" size="small">
          <el-table-column prop="request_id" label="申请 id" width="90" />
          <el-table-column label="发起方" width="90">
            <template #default="{ row }">{{ initiatedByLabel(row.initiated_by) }}</template>
          </el-table-column>
          <el-table-column prop="from_courier_id" label="原配送员 id" width="120" />
          <el-table-column prop="to_courier_id" label="接收配送员 id" width="120" />
          <el-table-column label="状态" width="100">
            <template #default="{ row }">{{ transferStatusLabel(row.status) }}</template>
          </el-table-column>
          <el-table-column prop="reason" label="原因" min-width="180" show-overflow-tooltip />
          <el-table-column label="申请时间" width="170">
            <template #default="{ row }">{{ formatTime(row.created_at) }}</template>
          </el-table-column>
          <el-table-column label="决定时间" width="170">
            <template #default="{ row }">{{ formatTime(row.decided_at) }}</template>
          </el-table-column>
        </el-table>
      </el-card>
    </template>

    <el-dialog v-model="assignVisible" title="后台派单" width="440px">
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
        <el-button type="primary" :loading="submitting" @click="submitAssign">确认派单</el-button>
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
        <el-button type="primary" :loading="submitting" @click="submitTransfer">确认强制转单</el-button>
      </template>
    </el-dialog>

    <el-dialog v-model="rejectVisible" title="登记异常 / 拒收" width="480px">
      <el-form label-width="100px">
        <el-form-item label="处理方式" required>
          <el-radio-group v-model="dialogForm.action">
            <el-radio value="retry">异常重派（重新配送）</el-radio>
            <el-radio value="return">整单拒收退回（生成退货入库单）</el-radio>
          </el-radio-group>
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
        <el-button @click="rejectVisible = false">取消</el-button>
        <el-button type="primary" :loading="submitting" @click="submitReject">确认登记</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.task-detail {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.toolbar {
  display: flex;
  gap: 12px;
  align-items: center;
}

.task-no {
  color: var(--color-text-primary);
  font-family: var(--font-family-mono);
  font-size: var(--font-mono-size);
  font-weight: 600;
}

.spacer {
  flex: 1;
}

.card-header {
  display: flex;
  align-items: center;
  justify-content: space-between;
}

.actions {
  display: flex;
  gap: 10px;
  align-items: center;
  flex-wrap: wrap;
  margin-top: 12px;
}

.hint {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.hint.inline {
  margin-left: 6px;
}

.error-body {
  display: flex;
  gap: 12px;
  font-size: var(--font-caption-size);
}

.request-id-actions {
  margin: 4px 0 0;
}

.inner-table {
  margin-top: 10px;
}

.recycle-hint {
  margin: 10px 0 0;
}
</style>
