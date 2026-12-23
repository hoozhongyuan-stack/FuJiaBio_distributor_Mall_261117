<script setup lang="ts">
/**
 * 归档中心（M5-05）：
 * - 归档批次（`archive.manage`）：订单保留 24 个月 / 库存流水 12 个月；批次 pending → running → completed | failed；
 * - 订单冷表 / 库存流水冷表（`archive.view`）：必须显式提供 from/to（YYYY-MM-DD 闭区间）；
 *   库存流水成本字段按 `cost.view` + `can_view_cost` 双条件返回（缺一为 null）；
 * - 3 项授权独立，逐页签由后端 403 判定并展示提示。
 */
import { reactive, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'

import {
  cancelArchiveBatch,
  createArchiveBatch,
  fetchArchiveBatch,
  fetchArchiveBatches,
  fetchArchivedOrders,
  fetchArchivedStock,
} from '@/api/endpoints'
import { ApiError, newIdempotencyKey } from '@/api/http'
import type { ArchiveBatch, ArchivedOrderRow, ArchivedStockRow } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { useQueryTab } from '@/composables/useQueryTab'
import { formatCent } from '@/utils/money'
import { decimalYuanText } from '@/views/reports/reports'
import {
  archiveStatusLabel,
  archiveTypeLabel,
  batchSummaryText,
  describeArchiveError,
  validateArchiveQueryRange,
} from './archiveCenter'
import type { ArchiveType } from './archiveCenter'

type Tab = 'batches' | 'orders' | 'stock'

const ARCHIVE_TAB_KEYS: readonly Tab[] = ['batches', 'orders', 'stock']
const activeTab = useQueryTab<Tab>(ARCHIVE_TAB_KEYS, 'batches')

const batchSkeletonColumns = [
  { span: 170, bar: 72 },
  { span: 110, bar: 55 },
  { span: 100, bar: 52 },
  { span: 100, bar: 52 },
  { span: 240, bar: 80 },
  { span: 160, bar: 68 },
  { span: 150, bar: 48 },
]

const orderSkeletonColumns = [
  { span: 170, bar: 72 },
  { span: 140, bar: 64 },
  { span: 140, bar: 68 },
  { span: 110, bar: 52 },
  { span: 110, bar: 55 },
  { span: 110, bar: 55 },
  { span: 110, bar: 55 },
  { span: 190, bar: 68 },
]

const stockSkeletonColumns = [
  { span: 140, bar: 66 },
  { span: 130, bar: 62 },
  { span: 140, bar: 68 },
  { span: 130, bar: 56 },
  { span: 100, bar: 50 },
  { span: 140, bar: 55 },
  { span: 130, bar: 55 },
  { span: 190, bar: 68 },
]

const batchLoading = ref(false)
const batchForbidden = ref(false)
const batchError = ref('')
const batchNotice = ref('')
const batches = ref<ArchiveBatch[]>([])
const batchTotal = ref(0)
const createType = ref<ArchiveType>('orders')
const creating = ref(false)
const cancellingNo = ref('')
const detailVisible = ref(false)
const detailLoading = ref(false)
const detail = ref<ArchiveBatch | null>(null)

const ordersLoading = ref(false)
const ordersForbidden = ref(false)
const ordersError = ref('')
const orderQuery = reactive({ from: '', to: '', warehouseId: '' })
const orderRows = ref<ArchivedOrderRow[]>([])
const orderTotal = ref(0)

const stockLoading = ref(false)
const stockForbidden = ref(false)
const stockError = ref('')
const stockQuery = reactive({ from: '', to: '', warehouseId: '', skuId: '' })
const stockRows = ref<ArchivedStockRow[]>([])
const stockTotal = ref(0)
const stockCostVisible = ref(false)

function positiveInt(raw: string): number | undefined {
  const text = raw.trim()
  if (!text) return undefined
  const value = Number(text)
  return Number.isInteger(value) && value > 0 ? value : undefined
}

function optionalIdError(raw: string, label: string): string {
  if (!raw.trim()) return ''
  return positiveInt(raw) === undefined ? `${label}必须为正整数` : ''
}

async function loadBatches(): Promise<void> {
  batchLoading.value = true
  batchError.value = ''
  try {
    const res = await fetchArchiveBatches({ page: 1, page_size: 20 })
    batches.value = res.items
    batchTotal.value = res.page.total
    batchForbidden.value = false
  } catch (caught) {
    const text = describeArchiveError(caught)
    batchError.value = text
    if (caught instanceof ApiError && caught.status === 403) {
      batchForbidden.value = true
      batches.value = []
    }
    ElMessage.error(text)
  } finally {
    batchLoading.value = false
  }
}

async function createBatchNow(): Promise<void> {
  batchNotice.value = ''
  batchError.value = ''
  creating.value = true
  try {
    const batch = await createArchiveBatch(
      { archive_type: createType.value },
      newIdempotencyKey('archive-batch'),
    )
    batchNotice.value = `归档批次已创建：${batch.batch_no}（等待后台执行）`
    ElMessage.success(batchNotice.value)
    await loadBatches()
  } catch (caught) {
    const text = describeArchiveError(caught)
    batchError.value = text
    ElMessage.error(text)
    if (caught instanceof ApiError && caught.status === 409) {
      await loadBatches()
      batchError.value = text
    }
  } finally {
    creating.value = false
  }
}

async function cancelBatch(batch: ArchiveBatch): Promise<void> {
  batchNotice.value = ''
  batchError.value = ''
  cancellingNo.value = batch.batch_no
  try {
    const updated = await cancelArchiveBatch(batch.batch_no, newIdempotencyKey('archive-cancel'))
    batchNotice.value = `归档批次已取消：${updated.batch_no}（状态 ${archiveStatusLabel(updated.status)}）`
    ElMessage.success(batchNotice.value)
    await loadBatches()
  } catch (caught) {
    const text = describeArchiveError(caught)
    batchError.value = text
    ElMessage.error(text)
    if (caught instanceof ApiError && caught.status === 409) {
      await loadBatches()
      batchError.value = text
    }
  } finally {
    cancellingNo.value = ''
  }
}

async function openDetail(batch: ArchiveBatch): Promise<void> {
  detailLoading.value = true
  detail.value = null
  try {
    detail.value = await fetchArchiveBatch(batch.batch_no)
    detailVisible.value = true
  } catch (caught) {
    const text = describeArchiveError(caught)
    batchError.value = text
    ElMessage.error(text)
  } finally {
    detailLoading.value = false
  }
}

async function loadOrders(): Promise<void> {
  ordersError.value = ''
  const rangeError = validateArchiveQueryRange(orderQuery.from, orderQuery.to)
  if (rangeError) {
    ordersError.value = rangeError
    ElMessage.error(rangeError)
    return
  }
  const whError = optionalIdError(orderQuery.warehouseId, '仓库 ID ')
  if (whError) {
    ordersError.value = whError
    ElMessage.error(whError)
    return
  }
  ordersLoading.value = true
  try {
    const res = await fetchArchivedOrders({
      from: orderQuery.from.trim(),
      to: orderQuery.to.trim(),
      warehouse_id: positiveInt(orderQuery.warehouseId),
      page: 1,
      page_size: 20,
    })
    orderRows.value = res.items
    orderTotal.value = res.page.total
    ordersForbidden.value = false
  } catch (caught) {
    const text = describeArchiveError(caught)
    ordersError.value = text
    if (caught instanceof ApiError && caught.status === 403) {
      ordersForbidden.value = true
      orderRows.value = []
    }
    ElMessage.error(text)
  } finally {
    ordersLoading.value = false
  }
}

async function loadStock(): Promise<void> {
  stockError.value = ''
  const rangeError = validateArchiveQueryRange(stockQuery.from, stockQuery.to)
  if (rangeError) {
    stockError.value = rangeError
    ElMessage.error(rangeError)
    return
  }
  const whError = optionalIdError(stockQuery.warehouseId, '仓库 ID ')
  if (whError) {
    stockError.value = whError
    ElMessage.error(whError)
    return
  }
  const skuError = optionalIdError(stockQuery.skuId, '规格 ID ')
  if (skuError) {
    stockError.value = skuError
    ElMessage.error(skuError)
    return
  }
  stockLoading.value = true
  try {
    const res = await fetchArchivedStock({
      from: stockQuery.from.trim(),
      to: stockQuery.to.trim(),
      warehouse_id: positiveInt(stockQuery.warehouseId),
      sku_id: positiveInt(stockQuery.skuId),
      page: 1,
      page_size: 20,
    })
    stockRows.value = res.items
    stockTotal.value = res.page.total
    stockCostVisible.value = res.cost_visible
    stockForbidden.value = false
  } catch (caught) {
    const text = describeArchiveError(caught)
    stockError.value = text
    if (caught instanceof ApiError && caught.status === 403) {
      stockForbidden.value = true
      stockRows.value = []
    }
    ElMessage.error(text)
  } finally {
    stockLoading.value = false
  }
}

watch(
  activeTab,
  (tab) => {
    if (tab === 'batches') void loadBatches()
    else if (tab === 'orders') void loadOrders()
    else void loadStock()
  },
  { immediate: true },
)
</script>

<template>
  <div class="archive-view">
    <PageHeader title="归档中心" description="归档批次执行、订单冷表与库存流水冷表查询" />

    <template v-if="activeTab === 'batches'">
        <el-card shadow="never" class="list-card">
          <div class="blockhead">
            <span class="blockhead__title">归档执行</span>
            <span class="blockhead__hint">
              订单保留 24 个月 / 库存流水保留 12 个月；只追加冷表、不删热表
            </span>
          </div>
          <div class="card-toolbar">
            <select v-model="createType" data-test="archive-type" class="native-select">
              <option value="orders">订单（24 个月）</option>
              <option value="stock">库存流水（12 个月）</option>
            </select>
            <el-button
              type="primary"
              :loading="creating"
              data-test="create-archive-batch"
              @click="createBatchNow"
            >
              创建归档批次
            </el-button>
            <el-button :loading="batchLoading" data-test="batch-refresh" @click="loadBatches">刷新</el-button>
          </div>
          <div class="card-pad">
            <el-alert
              v-if="batchForbidden"
              type="error"
              :closable="false"
              show-icon
              title="无权限访问归档批次（需要 archive.manage 授权）"
              data-test="batch-forbidden"
            />
            <el-alert
              v-if="batchError"
              type="error"
              :closable="false"
              :title="batchError"
              data-test="batch-error"
            />
            <el-alert
              v-if="batchNotice"
              type="success"
              :closable="false"
              :title="batchNotice"
              data-test="batch-notice"
            />
          </div>
          <TableSkeleton
            v-if="batchLoading && batches.length === 0"
            :rows="8"
            :columns="batchSkeletonColumns"
          />
          <div
            v-else-if="!batchLoading && batches.length === 0 && !batchError && !batchForbidden"
            class="card-pad"
          >
            <el-empty>
              <template #description>
                <p>还没有归档批次</p>
                <p class="el-empty__desc">选择类型后创建归档批次，执行结果会展示在这里</p>
              </template>
              <el-button type="primary" :loading="creating" @click="createBatchNow">创建归档批次</el-button>
            </el-empty>
          </div>
          <el-table v-else v-loading="batchLoading" :data="batches" row-key="batch_no" data-test="batches-table">
            <el-table-column prop="batch_no" label="批次号" min-width="170" />
            <el-table-column label="类型" min-width="110">
              <template #default="{ row }">{{ archiveTypeLabel(row.archive_type) }}</template>
            </el-table-column>
            <el-table-column label="状态" min-width="100">
              <template #default="{ row }">{{ archiveStatusLabel(row.status) }}</template>
            </el-table-column>
            <el-table-column label="保留期" min-width="100">
              <template #default="{ row }">{{ row.retention_months }} 个月</template>
            </el-table-column>
            <el-table-column label="结果摘要" min-width="240">
              <template #default="{ row }">{{ batchSummaryText(row) }}</template>
            </el-table-column>
            <el-table-column label="错误" min-width="160">
              <template #default="{ row }">{{ row.error ?? '—' }}</template>
            </el-table-column>
            <el-table-column label="操作" width="150" fixed="right">
              <template #default="{ row }">
                <el-button link type="primary" size="small" data-test="batch-detail" @click="openDetail(row)">
                  详情
                </el-button>
                <el-button
                  v-if="row.status === 'pending' || row.status === 'running'"
                  link
                  type="danger"
                  size="small"
                  :loading="cancellingNo === row.batch_no"
                  data-test="batch-cancel"
                  @click="cancelBatch(row)"
                >
                  取消
                </el-button>
              </template>
            </el-table-column>
          </el-table>
          <div v-if="batches.length > 0" class="list-pager">
            <span class="pager-note">共 {{ batchTotal }} 个批次</span>
          </div>
        </el-card>
    </template>

    <template v-else-if="activeTab === 'orders'">
        <el-card shadow="never" class="list-card">
          <div class="blockhead">
            <span class="blockhead__title">订单冷表查询</span>
            <span class="blockhead__hint">archived_orders；显式日期区间必填</span>
          </div>
          <div class="card-toolbar">
            <el-input v-model="orderQuery.from" data-test="orders-from" placeholder="开始日期 YYYY-MM-DD" style="width: 180px" />
            <el-input v-model="orderQuery.to" data-test="orders-to" placeholder="结束日期 YYYY-MM-DD" style="width: 180px" />
            <el-input v-model="orderQuery.warehouseId" data-test="orders-warehouse" placeholder="仓库 ID（可选）" style="width: 140px" />
            <el-button type="primary" :loading="ordersLoading" data-test="search-orders" @click="loadOrders">
              查询
            </el-button>
          </div>
          <div class="card-pad">
            <el-alert
              v-if="ordersForbidden"
              type="error"
              :closable="false"
              show-icon
              title="无权限查询订单冷表（需要 archive.view 授权）"
              data-test="orders-forbidden"
            />
            <el-alert v-if="ordersError" type="error" :closable="false" :title="ordersError" data-test="orders-error" />
          </div>
          <TableSkeleton
            v-if="ordersLoading && orderRows.length === 0"
            :rows="8"
            :columns="orderSkeletonColumns"
          />
          <div
            v-else-if="!ordersLoading && orderRows.length === 0 && !ordersError && !ordersForbidden"
            class="card-pad"
          >
            <el-empty>
              <template #description>
                <p>还没有归档订单</p>
                <p class="el-empty__desc">填写开始与结束日期后查询订单冷表</p>
              </template>
              <el-button type="primary" :loading="ordersLoading" @click="loadOrders">查询</el-button>
            </el-empty>
          </div>
          <el-table v-else v-loading="ordersLoading" :data="orderRows" row-key="order_id" data-test="orders-table">
            <el-table-column prop="order_no" label="订单号" min-width="170" />
            <el-table-column prop="customer_name" label="客户" min-width="140" />
            <el-table-column prop="warehouse_name" label="仓库" min-width="140" />
            <el-table-column prop="status" label="状态" min-width="110" />
            <el-table-column label="应付(元)" min-width="110" align="right">
              <template #default="{ row }"><span class="num">{{ formatCent(row.payable_cent) }}</span></template>
            </el-table-column>
            <el-table-column label="实付(元)" min-width="110" align="right">
              <template #default="{ row }"><span class="num">{{ formatCent(row.paid_cent) }}</span></template>
            </el-table-column>
            <el-table-column label="已退(元)" min-width="110" align="right">
              <template #default="{ row }"><span class="num">{{ formatCent(row.refunded_cent) }}</span></template>
            </el-table-column>
            <el-table-column prop="placed_at" label="下单时间" min-width="190" />
          </el-table>
          <div v-if="orderRows.length > 0" class="list-pager">
            <span class="pager-note">共 {{ orderTotal }} 条订单冷数据</span>
          </div>
        </el-card>
    </template>

    <template v-else>
        <el-card shadow="never" class="list-card">
          <div class="blockhead">
            <span class="blockhead__title">库存流水冷表查询</span>
            <span class="blockhead__hint">archived_stock_movements；显式日期区间必填</span>
          </div>
          <div class="card-toolbar">
            <el-input v-model="stockQuery.from" data-test="stock-from" placeholder="开始日期 YYYY-MM-DD" style="width: 180px" />
            <el-input v-model="stockQuery.to" data-test="stock-to" placeholder="结束日期 YYYY-MM-DD" style="width: 180px" />
            <el-input v-model="stockQuery.warehouseId" data-test="stock-warehouse" placeholder="仓库 ID（可选）" style="width: 140px" />
            <el-input v-model="stockQuery.skuId" data-test="stock-sku" placeholder="规格 ID（可选）" style="width: 140px" />
            <el-button type="primary" :loading="stockLoading" data-test="search-stock" @click="loadStock">
              查询
            </el-button>
          </div>
          <div class="card-pad">
            <el-alert
              v-if="stockForbidden"
              type="error"
              :closable="false"
              show-icon
              title="无权限查询库存流水冷表（需要 archive.view 授权）"
              data-test="stock-forbidden"
            />
            <el-alert v-if="stockError" type="error" :closable="false" :title="stockError" data-test="stock-error" />
            <el-alert
              v-if="!stockCostVisible && stockRows.length > 0"
              type="info"
              :closable="false"
              title="成本字段已隐藏（需同时具备 cost.view 授权与权限组 can_view_cost）"
              data-test="stock-cost-hidden"
            />
          </div>
          <TableSkeleton
            v-if="stockLoading && stockRows.length === 0"
            :rows="8"
            :columns="stockSkeletonColumns"
          />
          <div
            v-else-if="!stockLoading && stockRows.length === 0 && !stockError && !stockForbidden"
            class="card-pad"
          >
            <el-empty>
              <template #description>
                <p>还没有归档流水</p>
                <p class="el-empty__desc">填写开始与结束日期后查询库存流水冷表</p>
              </template>
              <el-button type="primary" :loading="stockLoading" @click="loadStock">查询</el-button>
            </el-empty>
          </div>
          <el-table v-else v-loading="stockLoading" :data="stockRows" row-key="movement_id" data-test="stock-table">
            <el-table-column prop="warehouse_name" label="仓库" min-width="140" />
            <el-table-column prop="sku_code" label="规格编码" min-width="130" />
            <el-table-column prop="product_name" label="商品" min-width="140" />
            <el-table-column prop="kind" label="类型" min-width="130" />
            <el-table-column prop="qty_delta" label="数量变动" min-width="100" />
            <el-table-column label="单位成本(元)" min-width="140" align="right">
              <template #default="{ row }">
                <span class="num">{{ row.unit_cost === null ? '—' : decimalYuanText(row.unit_cost) }}</span>
              </template>
            </el-table-column>
            <el-table-column label="金额(元)" min-width="130" align="right">
              <template #default="{ row }">
                <span class="num">{{ row.amount_delta === null ? '—' : decimalYuanText(row.amount_delta) }}</span>
              </template>
            </el-table-column>
            <el-table-column prop="created_at" label="发生时间" min-width="190" />
          </el-table>
          <div v-if="stockRows.length > 0" class="list-pager">
            <span class="pager-note">共 {{ stockTotal }} 条流水冷数据</span>
          </div>
        </el-card>
    </template>

    <el-dialog v-model="detailVisible" title="归档批次详情" width="560px">
      <div v-if="detailLoading" data-test="batch-detail-loading">加载中…</div>
      <div v-else-if="detail" data-test="batch-detail-body">
        <p>批次号：{{ detail.batch_no }}</p>
        <p>类型：{{ archiveTypeLabel(detail.archive_type) }}（保留 {{ detail.retention_months }} 个月）</p>
        <p>状态：{{ archiveStatusLabel(detail.status) }}</p>
        <p>截止时间：{{ detail.cutoff_at }}</p>
        <p>结果：{{ batchSummaryText(detail) }}</p>
        <p>错误：{{ detail.error ?? '—' }}</p>
        <p>开始：{{ detail.started_at ?? '—' }} ｜ 认领：{{ detail.processing_at ?? '—' }} ｜ 完成：{{ detail.finished_at ?? '—' }}</p>
      </div>
    </el-dialog>
  </div>
</template>

<style scoped>
.archive-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.native-select {
  height: var(--control-height-md);
  padding: 0 8px;
  border: 1px solid var(--color-border-strong);
  border-radius: var(--radius-input);
  background: var(--color-bg-container);
  color: var(--color-text-primary);
}

/* 无分页控件的卡底：只承载「共 N 条」口径，位置与带分页的卡底一致 */
.pager-note {
  margin-right: auto;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}
</style>
