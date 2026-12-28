<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { useRouter } from 'vue-router'
import { ElMessage, ElMessageBox } from 'element-plus'

import {
  assignTask,
  batchAssignTasks,
  createTransferRequest,
  fetchCouriers,
  fetchDeliveryTasks,
  publishTask,
} from '@/api/delivery'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type { BatchActionResult, Courier, DeliveryTask } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import CourierCell from '@/components/delivery/CourierCell.vue'
import TaskStatusTag from '@/components/delivery/TaskStatusTag.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { hasPermission, useSession } from '@/stores/session'
import { formatCent } from '@/utils/money'
import { expectedSlotLabel } from '@/utils/status'
import {
  buildTaskQuery,
  describeTaskError,
  emptyTaskFilters,
  showTaskFee,
  taskListEmptyText,
  taskListForbiddenText,
  type TaskFilters,
} from './taskList'

const router = useRouter()
const { state } = useSession()

const PAGE_SIZE = 20

const skeletonColumns = [
  { span: 170, bar: 72 },
  { span: 170, bar: 70 },
  { span: 150, bar: 78 },
  { span: 110, bar: 60 },
  { span: 100, bar: 50 },
  { span: 100, bar: 50 },
  { span: 120, bar: 55 },
  { span: 110, bar: 52 },
  { span: 130, bar: 62 },
  { span: 100, bar: 55 },
  { span: 90, bar: 48 },
  { span: 170, bar: 68 },
  { span: 90, bar: 45 },
  { span: 200, bar: 48 },
]
const filters = reactive<TaskFilters>(emptyTaskFilters())
const page = ref(1)
const total = ref(0)
const items = ref<DeliveryTask[]>([])
const loading = ref(false)
const error = ref<ApiError | null>(null)
const forbiddenText = ref('')

const canManage = computed(() => hasPermission('delivery.manage'))
const hasActiveFilters = computed(() => {
  const empty = emptyTaskFilters()
  return (Object.keys(empty) as (keyof TaskFilters)[]).some((key) => filters[key] !== empty[key])
})
const showFee = computed(() =>
  showTaskFee(state.me?.can_view_cost, hasPermission('cost.view')),
)

const assignVisible = ref(false)
const transferVisible = ref(false)
const submitting = ref(false)
const couriers = ref<Courier[]>([])
const dialogTask = ref<DeliveryTask | null>(null)
const dialogForm = reactive({ courierId: undefined as number | undefined, reason: '' })

// P1-1：批量派动作条（S15：跨页累积、单次上限 200、逐条部分成功）。
// 用 reserve-selection 跨页保留勾选；selectedRows 为当前选中行的权威来源。
const MAX_BATCH_ASSIGN = 200
const selectedRows = ref<DeliveryTask[]>([])
const taskTableRef = ref<{ clearSelection: () => void; toggleRowSelection: (row: DeliveryTask, selected?: boolean) => void } | null>(null)
const batchAssignVisible = ref(false)
const batchSubmitting = ref(false)
const batchForm = reactive({ courierId: undefined as number | undefined })
const batchResult = ref<BatchActionResult | null>(null)
const batchResultVisible = ref(false)

const selectedCount = computed(() => selectedRows.value.length)
const selectedOverLimit = computed(() => selectedCount.value > MAX_BATCH_ASSIGN)
const selectedNearLimit = computed(
  () => selectedCount.value >= MAX_BATCH_ASSIGN - 20 && selectedCount.value <= MAX_BATCH_ASSIGN,
)

function onSelectionChange(rows: DeliveryTask[]): void {
  selectedRows.value = rows
}

function clearSelection(): void {
  selectedRows.value = []
  taskTableRef.value?.clearSelection()
}

function selectedTaskNos(): string[] {
  return selectedRows.value.map((row) => row.task_no)
}

function failedRef(item: { task_no?: string; receipt_id?: number }): string {
  return item.task_no ?? (item.receipt_id !== undefined ? `#${item.receipt_id}` : '—')
}

async function openBatchAssign(): Promise<void> {
  if (selectedRows.value.length === 0) {
    ElMessage.warning('请先勾选要派单的任务')
    return
  }
  if (selectedOverLimit.value) {
    ElMessage.warning(`单次批量派单上限 ${MAX_BATCH_ASSIGN} 条，已选 ${selectedCount.value} 条，请先减少勾选`)
    return
  }
  batchForm.courierId = undefined
  await loadCouriers()
  batchAssignVisible.value = true
}

async function submitBatchAssign(): Promise<void> {
  if (!batchForm.courierId) {
    ElMessage.warning('请选择配送员')
    return
  }
  const taskNos = selectedTaskNos()
  if (taskNos.length === 0) {
    ElMessage.warning('请先勾选要派单的任务')
    return
  }
  batchSubmitting.value = true
  try {
    const result = await batchAssignTasks(taskNos, batchForm.courierId, newIdempotencyKey('batch-assign'))
    batchAssignVisible.value = false
    batchResult.value = result
    batchResultVisible.value = true
    clearSelection()
    await load()
  } catch (caught) {
    // 命中 5xx/锁超时（503/409 processing）属于整批中止，按系统错误展示，
    // 不能混同为「部分成功」的业务失败。
    await handleActionError(caught, '批量派单失败')
  } finally {
    batchSubmitting.value = false
  }
}

async function copyBatchFailures(): Promise<void> {
  const result = batchResult.value
  if (!result) return
  const text = result.failed
    .map((item) => `${failedRef(item)}：${item.code} ${item.reason}`)
    .join('\n')
  // P2-g：await + try/catch，复制失败要提示，不能无脑「已复制」。
  try {
    await navigator.clipboard.writeText(text)
    ElMessage.success('失败明细已复制')
  } catch {
    ElMessage.warning('复制失败，请手动选择文本复制')
  }
}

function formatTime(value: string | null | undefined): string {
  if (!value) return '—'
  return new Date(value).toLocaleString('zh-CN', { hour12: false })
}

async function load(): Promise<void> {
  loading.value = true
  error.value = null
  forbiddenText.value = ''
  try {
    const data = await fetchDeliveryTasks(buildTaskQuery(filters, page.value, PAGE_SIZE))
    items.value = data.items
    total.value = data.meta.total
  } catch (caught) {
    const failure = describeTaskError(caught)
    if (failure.kind === 'forbidden') {
      forbiddenText.value = taskListForbiddenText()
      items.value = []
      total.value = 0
      return
    }
    if (failure.kind === 'conflict') {
      ElMessage.warning(`${failure.message}，已刷新列表`)
      await load()
      return
    }
    if (caught instanceof ApiError) {
      error.value = caught
      items.value = []
      total.value = 0
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

async function search(): Promise<void> {
  page.value = 1
  // P2-h：筛选变化后清空选择（避免跨筛选保留的歧义）。
  clearSelection()
  await load()
}

async function resetFilters(): Promise<void> {
  Object.assign(filters, emptyTaskFilters())
  page.value = 1
  // P2-h：重置筛选后清空选择。
  clearSelection()
  await load()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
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

async function openAssign(row: DeliveryTask): Promise<void> {
  dialogTask.value = row
  dialogForm.courierId = undefined
  dialogForm.reason = ''
  await loadCouriers()
  assignVisible.value = true
}

async function openForceTransfer(row: DeliveryTask): Promise<void> {
  dialogTask.value = row
  dialogForm.courierId = undefined
  dialogForm.reason = ''
  await loadCouriers()
  transferVisible.value = true
}

async function handleActionError(caught: unknown, fallback: string): Promise<void> {
  const failure = describeTaskError(caught)
  if (failure.kind === 'conflict') {
    ElMessage.warning(`${failure.message}，已刷新列表`)
    await load()
    return
  }
  if (caught instanceof ApiError) {
    if (caught.status === 422) {
      const detail = caught.details[0]?.reason ?? caught.message
      ElMessage.error(`${detail}（${caught.code}）`)
      return
    }
    ElMessage.error(`${failure.message || fallback}`)
    return
  }
  ElMessage.error(fallback)
}

async function submitAssign(): Promise<void> {
  if (!dialogTask.value) return
  if (!dialogForm.courierId) {
    ElMessage.warning('请选择配送员')
    return
  }
  submitting.value = true
  try {
    await assignTask(
      dialogTask.value.task_no,
      dialogForm.courierId,
      newIdempotencyKey('task-assign'),
    )
    ElMessage.success('派单成功')
    assignVisible.value = false
    await load()
  } catch (caught) {
    await handleActionError(caught, '派单失败')
  } finally {
    submitting.value = false
  }
}

async function submitForceTransfer(): Promise<void> {
  if (!dialogTask.value) return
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
      dialogTask.value.task_no,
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

async function onPublish(row: DeliveryTask): Promise<void> {
  try {
    await ElMessageBox.confirm(`确认发布任务 ${row.task_no} 到抢单大厅？`, '发布抢单', {
      type: 'warning',
    })
  } catch {
    return
  }
  try {
    await publishTask(row.task_no, newIdempotencyKey('task-publish'))
    ElMessage.success('已发布抢单')
    await load()
  } catch (caught) {
    await handleActionError(caught, '发布抢单失败')
  }
}

function openDetail(row: DeliveryTask): void {
  void router.push({ name: 'delivery-task-detail', params: { taskNo: row.task_no } })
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
  <div class="task-list">
    <PageHeader
      title="配送任务"
      description="按状态、配送员、仓库与区域筛选配送任务，动作由后端 allowed_actions 决定"
    />

    <el-card shadow="never" class="list-card">
      <div class="card-toolbar">
        <el-form :model="filters" inline>
          <el-form-item label="任务状态">
            <el-select v-model="filters.status" clearable placeholder="全部" style="width: 120px">
              <el-option label="待分配" value="pending_assign" />
              <el-option label="待抢单" value="pending_grab" />
              <el-option label="待配送" value="pending_delivery" />
              <el-option label="配送中" value="delivering" />
              <el-option label="已签收" value="completed" />
              <el-option label="已取消" value="cancelled" />
            </el-select>
          </el-form-item>
          <el-form-item label="配送员 id">
            <el-input v-model="filters.courierId" clearable style="width: 100px" />
          </el-form-item>
          <el-form-item label="仓库 id">
            <el-input v-model="filters.warehouseId" clearable style="width: 100px" />
          </el-form-item>
          <el-form-item label="配送区域 id">
            <el-input v-model="filters.deliveryAreaId" clearable style="width: 100px" />
          </el-form-item>
          <el-form-item label="仅 COD">
            <el-switch v-model="filters.codOnly" />
          </el-form-item>
          <el-form-item label="仅异常">
            <el-switch v-model="filters.abnormalOnly" />
          </el-form-item>
          <el-form-item>
            <el-button type="primary" :loading="loading" @click="search">查询</el-button>
            <el-button @click="resetFilters">清空筛选</el-button>
          </el-form-item>
        </el-form>
      </div>

      <div class="blockhead">
        <span class="blockhead__title">配送任务列表</span>
        <span class="blockhead__hint">范围由后端注入，条数见分页器</span>
      </div>

      <!-- P1-1：批量派动作条（跨页保留勾选，单次上限 200） -->
      <div
        v-if="canManage && selectedCount > 0"
        class="batch-bar"
        :class="{ 'batch-bar--warn': selectedNearLimit, 'batch-bar--over': selectedOverLimit }"
        data-test="batch-bar"
      >
        <span class="batch-bar__text">
          已选 {{ selectedCount }} 行（跨页保留）
          <template v-if="selectedNearLimit && !selectedOverLimit">，接近单次上限 {{ MAX_BATCH_ASSIGN }} 行</template>
          <template v-if="selectedOverLimit">，已超限（单次上限 {{ MAX_BATCH_ASSIGN }} 行）</template>
        </span>
        <el-button
          type="primary"
          size="small"
          data-test="batch-assign-open"
          :disabled="selectedOverLimit"
          @click="openBatchAssign"
        >
          批量派单
        </el-button>
        <el-button link size="small" data-test="batch-clear" @click="clearSelection">清空</el-button>
      </div>

      <TableSkeleton v-if="loading && items.length === 0" :rows="8" :columns="skeletonColumns" />

      <el-alert v-else-if="forbiddenText" type="error" :closable="false" show-icon :title="forbiddenText" />

      <el-alert v-else-if="error" type="error" :closable="false" show-icon :title="error.message">
        <div class="error-body">
          <span>{{ error.code }}</span>
          <span v-if="error.requestId">
            request_id：{{ error.requestId }}
            <el-button link type="primary" size="small" @click="copyRequestId(error.requestId)">
              复制
            </el-button>
          </span>
        </div>
      </el-alert>

      <el-empty v-else-if="items.length === 0">
        <template #description>
          <p>{{ hasActiveFilters ? taskListEmptyText() : '还没有配送任务' }}</p>
          <p class="el-empty__desc">
            {{
              hasActiveFilters
                ? '试试调整任务状态、配送员或仓库条件后再查询'
                : '订单进入待配送后，可在这里发布抢单或派单'
            }}
          </p>
        </template>
        <el-button v-if="hasActiveFilters" type="primary" @click="resetFilters">清空筛选</el-button>
        <el-button v-else type="primary" :loading="loading" @click="load">刷新</el-button>
      </el-empty>

      <template v-else>
        <el-table
          :ref="taskTableRef"
          :data="items"
          v-loading="loading"
          row-key="task_no"
          @selection-change="onSelectionChange"
        >
          <el-table-column v-if="canManage" type="selection" width="42" reserve-selection />
          <el-table-column prop="task_no" label="任务号" width="170" />
          <el-table-column prop="order_no" label="订单号" width="170" />
          <el-table-column prop="customer_company" label="客户公司" min-width="150" show-overflow-tooltip />
          <el-table-column prop="warehouse_name" label="仓库" width="110" show-overflow-tooltip />
          <el-table-column label="区域" width="100">
            <template #default="{ row }">{{ row.delivery_area ?? '—' }}</template>
          </el-table-column>
          <el-table-column label="件数/箱数" width="100" align="right">
            <template #default="{ row }">{{ row.box_count }}</template>
          </el-table-column>
          <el-table-column label="应收（COD）" width="120" align="right">
            <template #default="{ row }">{{ formatCent(row.receivable_cent) }}</template>
          </el-table-column>
          <el-table-column v-if="showFee" label="配送费" width="110" align="right">
            <template #default="{ row }">
              {{ row.estimated_delivery_fee_cent === undefined ? '—' : formatCent(row.estimated_delivery_fee_cent) }}
            </template>
          </el-table-column>
          <el-table-column label="配送员" width="130">
            <template #default="{ row }">
              <CourierCell :name="row.courier_name" :phone="row.courier_phone" />
            </template>
          </el-table-column>
          <el-table-column label="状态" width="100">
            <template #default="{ row }"><TaskStatusTag :status="row.status" /></template>
          </el-table-column>
          <el-table-column label="期望时段" width="90">
            <template #default="{ row }">{{ expectedSlotLabel(row.expected_slot) }}</template>
          </el-table-column>
          <el-table-column label="发布时间" width="170">
            <template #default="{ row }">{{ formatTime(row.grab_published_at) }}</template>
          </el-table-column>
          <el-table-column label="异常" width="90">
            <template #default="{ row }">
              <el-tag v-if="row.abnormal_reason" type="danger" size="small" disable-transitions>
                异常
              </el-tag>
              <span v-else>—</span>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="230" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" @click="openDetail(row)">详情</el-button>
              <el-button
                v-if="canManage && (row.allowed_actions ?? []).includes('publish')"
                link
                type="primary"
                size="small"
                @click="onPublish(row)"
              >
                发布抢单
              </el-button>
              <el-button
                v-if="canManage && (row.allowed_actions ?? []).includes('assign')"
                link
                type="primary"
                size="small"
                @click="openAssign(row)"
              >
                派单
              </el-button>
              <el-button
                v-if="canManage && row.can_force_transfer"
                link
                type="warning"
                size="small"
                @click="openForceTransfer(row)"
              >
                强制转单
              </el-button>
            </template>
          </el-table-column>
        </el-table>

        <div class="list-pager">
          <el-pagination
            :current-page="page"
            :page-size="PAGE_SIZE"
            :total="total"
            layout="total, prev, pager, next, jumper"
            @current-change="changePage"
          />
        </div>
      </template>
    </el-card>

    <el-dialog v-model="assignVisible" title="后台派单" width="440px">
      <el-form label-width="90px">
        <el-form-item label="任务号">
          <span>{{ dialogTask?.task_no }}</span>
        </el-form-item>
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
        <el-form-item label="任务号">
          <span>{{ dialogTask?.task_no }}</span>
        </el-form-item>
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
        <el-button type="primary" :loading="submitting" @click="submitForceTransfer">
          确认强制转单
        </el-button>
      </template>
    </el-dialog>

    <!-- P1-1：批量派单确认（选择统一配送员） -->
    <el-dialog v-model="batchAssignVisible" title="批量派单" width="440px">
      <el-form label-width="90px">
        <el-form-item label="已选任务">
          <span>{{ selectedCount }} 条（单次上限 {{ MAX_BATCH_ASSIGN }} 条）</span>
        </el-form-item>
        <el-form-item label="配送员" required>
          <el-select v-model="batchForm.courierId" placeholder="选择在用配送员" style="width: 100%">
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
        <el-button @click="batchAssignVisible = false">取消</el-button>
        <el-button type="primary" :loading="batchSubmitting" data-test="batch-assign-confirm" @click="submitBatchAssign">
          确认批量派单
        </el-button>
      </template>
    </el-dialog>

    <!-- P1-1：批量结果（成功 N / 失败 M，失败明细可复制） -->
    <el-dialog v-model="batchResultVisible" title="批量派单结果" width="520px" data-test="batch-result">
      <template v-if="batchResult">
        <el-alert
          :type="batchResult.failed.length === 0 ? 'success' : 'warning'"
          :closable="false"
          show-icon
          class="batch-result__alert"
          :title="`成功 ${batchResult.succeeded.length} / 失败 ${batchResult.failed.length}（共 ${batchResult.total} 条）`"
        />
        <template v-if="batchResult.failed.length > 0">
          <div class="batch-result__head">
            <span>失败明细</span>
            <el-button link type="primary" size="small" data-test="batch-copy-failures" @click="copyBatchFailures">
              复制失败明细
            </el-button>
          </div>
          <el-table :data="batchResult.failed" size="small" max-height="260">
            <el-table-column label="任务号" width="160">
              <template #default="{ row }">{{ failedRef(row) }}</template>
            </el-table-column>
            <el-table-column prop="code" label="错误码" width="140" />
            <el-table-column prop="reason" label="原因" show-overflow-tooltip />
          </el-table>
        </template>
      </template>
      <template #footer>
        <el-button type="primary" @click="batchResultVisible = false">知道了</el-button>
      </template>
    </el-dialog>
  </div>
</template>

<style scoped>
.task-list {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.error-body {
  display: flex;
  gap: 12px;
  align-items: center;
  font-size: var(--font-caption-size);
}

/* P2-d：批量动作条样式收敛到语义 token（--el-color-warning-light-9 / danger-light-9），不硬编码色值 */
.batch-bar {
  display: flex;
  align-items: center;
  gap: 12px;
  padding: 8px 12px;
  margin-bottom: 8px;
  background: var(--el-color-info-light-9);
  border: 1px solid var(--color-border-subtle, #e4e7ed);
  border-radius: 6px;
}

.batch-bar--warn {
  border-color: var(--el-color-warning);
  background: var(--el-color-warning-light-9);
}

.batch-bar--over {
  border-color: var(--el-color-danger);
  background: var(--el-color-danger-light-9);
}

.batch-bar__text {
  flex: 1;
  font-size: var(--font-caption-size);
  color: var(--color-text-primary);
}

.batch-result__alert {
  margin-bottom: 12px;
}

.batch-result__head {
  display: flex;
  align-items: center;
  justify-content: space-between;
  margin-bottom: 8px;
  font-size: var(--font-caption-size);
  color: var(--color-text-primary);
}
</style>
