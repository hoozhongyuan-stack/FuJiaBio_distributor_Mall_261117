<script setup lang="ts">
import { computed, onMounted, reactive, ref } from 'vue'
import { useRouter } from 'vue-router'
import { ElMessage, ElMessageBox } from 'element-plus'

import {
  assignTask,
  createTransferRequest,
  fetchCouriers,
  fetchDeliveryTasks,
  publishTask,
} from '@/api/delivery'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type { Courier, DeliveryTask } from '@/api/types'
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
  await load()
}

async function resetFilters(): Promise<void> {
  Object.assign(filters, emptyTaskFilters())
  page.value = 1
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

function copyRequestId(requestId: string): void {
  void navigator.clipboard?.writeText(requestId)
  ElMessage.success('request_id 已复制')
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
        <el-table :data="items" v-loading="loading" row-key="task_no">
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
</style>
