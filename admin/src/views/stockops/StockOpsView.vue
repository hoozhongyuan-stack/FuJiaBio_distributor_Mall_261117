<script setup lang="ts">
import { onMounted, reactive, ref, watch } from 'vue'
import { ElMessage } from 'element-plus'

import { ApiError, newIdempotencyKey } from '@/api/http'
import {
  confirmStockCount,
  confirmStockOutbound,
  confirmTransferOut,
  fetchInTransit,
  fetchLossSummary,
  fetchShortageTickets,
  fetchStockCounts,
  fetchStockOutbounds,
  fetchTransfers,
  startStockCount,
} from '@/api/m4'
import { hasPermission, useSession } from '@/stores/session'
import { rowActions, rowNumber, rowStatus, rowText } from '@/views/m4/common'
import {
  countStatusLabel,
  describeStockOpsError,
  inTransitText,
  outboundKindLabel,
  outboundStatusLabel,
  stockActionEnabled,
  stockOpsEmptyText,
  ticketStatusLabel,
  transferStatusLabel,
} from './stockOps'

type Tab = 'counts' | 'tickets' | 'transfers' | 'outbounds' | 'in-transit' | 'loss'
type Row = Record<string, unknown>

const PAGE_SIZE = 20
const { state } = useSession()
const activeTab = ref<Tab>('counts')
const filters = reactive({ status: '', warehouseId: '' })

const items = ref<Row[]>([])
const page = ref(1)
const total = ref(0)
const loading = ref(false)
const forbiddenText = ref('')
const errorText = ref('')

const canOperate = () => hasPermission('stock.operate')
const costVisible = () => state.me?.can_view_cost === true && hasPermission('cost.view')

function positiveInt(raw: string): number | undefined {
  const value = Number(raw)
  return Number.isInteger(value) && value > 0 ? value : undefined
}

async function load(): Promise<void> {
  loading.value = true
  forbiddenText.value = ''
  errorText.value = ''
  const query = {
    status: filters.status || undefined,
    warehouse_id: positiveInt(filters.warehouseId),
    page: page.value,
    page_size: PAGE_SIZE,
  }
  try {
    let data: { items: Row[]; page: { total: number } }
    switch (activeTab.value) {
      case 'counts':
        data = (await fetchStockCounts(query)) as unknown as { items: Row[]; page: { total: number } }
        break
      case 'tickets':
        data = (await fetchShortageTickets(query)) as unknown as {
          items: Row[]
          page: { total: number }
        }
        break
      case 'transfers':
        data = (await fetchTransfers(query)) as unknown as {
          items: Row[]
          page: { total: number }
        }
        break
      case 'outbounds':
        data = (await fetchStockOutbounds(query)) as unknown as {
          items: Row[]
          page: { total: number }
        }
        break
      case 'in-transit':
        data = (await fetchInTransit({
          warehouse_id: positiveInt(filters.warehouseId),
          page: page.value,
          page_size: PAGE_SIZE,
        })) as unknown as { items: Row[]; page: { total: number } }
        break
      default:
        data = (await fetchLossSummary({
          warehouse_id: positiveInt(filters.warehouseId),
          page: page.value,
          page_size: PAGE_SIZE,
        })) as unknown as { items: Row[]; page: { total: number } }
    }
    items.value = data.items
    total.value = data.page.total
  } catch (caught) {
    const failure = describeStockOpsError(caught)
    items.value = []
    total.value = 0
    if (failure.kind === 'forbidden') {
      forbiddenText.value = failure.message
    } else if (caught instanceof ApiError) {
      errorText.value = `${failure.message}（request_id：${caught.requestId}）`
    } else {
      errorText.value = failure.message
    }
  } finally {
    loading.value = false
  }
}

async function search(): Promise<void> {
  page.value = 1
  await load()
}

async function resetFilters(): Promise<void> {
  filters.status = ''
  filters.warehouseId = ''
  await search()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
}

watch(activeTab, () => {
  void search()
})

async function run(action: () => Promise<unknown>, successText: string): Promise<void> {
  try {
    await action()
    ElMessage.success(successText)
    await load()
  } catch (caught) {
    const failure = describeStockOpsError(caught)
    ElMessage.warning(failure.message)
    if (failure.refresh) await load()
  }
}

onMounted(load)
</script>

<template>
  <div class="m4-page">
    <el-card shadow="never">
      <el-form :model="filters" inline>
        <el-form-item label="仓库 id">
          <el-input v-model="filters.warehouseId" clearable style="width: 110px" />
        </el-form-item>
        <el-form-item label="状态">
          <el-input v-model="filters.status" clearable placeholder="如 draft" style="width: 150px" />
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" @click="search">查询</el-button>
          <el-button @click="resetFilters">清空筛选</el-button>
        </el-form-item>
      </el-form>
    </el-card>

    <el-card shadow="never">
      <el-tabs v-model="activeTab">
        <el-tab-pane label="盘点单" name="counts" />
        <el-tab-pane label="缺货工单" name="tickets" />
        <el-tab-pane label="调拨单" name="transfers" />
        <el-tab-pane label="报损/其他出库" name="outbounds" />
        <el-tab-pane label="在途" name="in-transit" />
        <el-tab-pane label="损耗指标" name="loss" />
      </el-tabs>

      <el-skeleton v-if="loading" :rows="6" animated />
      <el-alert
        v-else-if="forbiddenText"
        type="error"
        :closable="false"
        show-icon
        :title="forbiddenText"
      />
      <el-alert v-else-if="errorText" type="error" :closable="false" show-icon :title="errorText" />
      <el-empty v-else-if="items.length === 0" :description="stockOpsEmptyText(activeTab)" />

      <template v-else>
        <el-table v-if="activeTab === 'counts'" :data="items" border stripe>
          <el-table-column label="盘点单号" width="170">
            <template #default="{ row }">{{ rowText(row, 'count_no') }}</template>
          </el-table-column>
          <el-table-column label="仓库 id" width="90">
            <template #default="{ row }">{{ rowNumber(row, 'warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="范围" width="110">
            <template #default="{ row }">{{ rowText(row, 'scope') }}</template>
          </el-table-column>
          <el-table-column label="状态" width="120">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ countStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="快照时间" width="180">
            <template #default="{ row }">{{ rowText(row, 'snapshot_at') }}</template>
          </el-table-column>
          <el-table-column label="操作" width="160" fixed="right">
            <template #default="{ row }">
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'start_count', canOperate())"
                link
                type="primary"
                size="small"
                @click="
                  run(
                    () => startStockCount(rowText(row, 'count_no'), newIdempotencyKey('count-start')),
                    '已开始盘点',
                  )
                "
              >
                开始盘点
              </el-button>
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'confirm_count', canOperate())"
                link
                type="success"
                size="small"
                @click="
                  run(
                    () =>
                      confirmStockCount(rowText(row, 'count_no'), newIdempotencyKey('count-confirm')),
                    '盘点已确认',
                  )
                "
              >
                确认盘点
              </el-button>
              <span
                v-if="
                  !stockActionEnabled(rowActions(row), 'start_count', canOperate()) &&
                  !stockActionEnabled(rowActions(row), 'confirm_count', canOperate())
                "
              >
                —
              </span>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'tickets'" :data="items" border stripe>
          <el-table-column label="工单 id" width="90">
            <template #default="{ row }">{{ rowNumber(row, 'id') }}</template>
          </el-table-column>
          <el-table-column label="订单 id" width="100">
            <template #default="{ row }">{{ rowNumber(row, 'order_id') }}</template>
          </el-table-column>
          <el-table-column label="仓库 id" width="90">
            <template #default="{ row }">{{ rowNumber(row, 'warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="规格 id" width="90">
            <template #default="{ row }">{{ rowNumber(row, 'sku_id') }}</template>
          </el-table-column>
          <el-table-column label="缺口量" width="100" align="right">
            <template #default="{ row }">{{ rowNumber(row, 'shortage_qty') }}</template>
          </el-table-column>
          <el-table-column label="状态" width="120">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ ticketStatusLabel(rowStatus(row)) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column label="处理结果" min-width="140" show-overflow-tooltip>
            <template #default="{ row }">{{ rowText(row, 'result') }}</template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'transfers'" :data="items" border stripe>
          <el-table-column label="调拨单号" width="170">
            <template #default="{ row }">{{ rowText(row, 'transfer_no') }}</template>
          </el-table-column>
          <el-table-column label="调出仓" width="90">
            <template #default="{ row }">{{ rowNumber(row, 'from_warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="调入仓" width="90">
            <template #default="{ row }">{{ rowNumber(row, 'to_warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="业务日" width="120">
            <template #default="{ row }">{{ rowText(row, 'business_date') }}</template>
          </el-table-column>
          <el-table-column label="在途量" width="100" align="right">
            <template #default="{ row }">{{ rowNumber(row, 'in_transit_base') }}</template>
          </el-table-column>
          <el-table-column label="状态" width="120">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>
                {{ transferStatusLabel(rowStatus(row)) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="140" fixed="right">
            <template #default="{ row }">
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'confirm_transfer_out', canOperate())"
                link
                type="primary"
                size="small"
                @click="
                  run(
                    () =>
                      confirmTransferOut(
                        rowText(row, 'transfer_no'),
                        newIdempotencyKey('transfer-out'),
                      ),
                    '调出已确认',
                  )
                "
              >
                调出确认
              </el-button>
              <span v-else>—</span>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'outbounds'" :data="items" border stripe>
          <el-table-column label="出库单号" width="170">
            <template #default="{ row }">{{ rowText(row, 'outbound_no') }}</template>
          </el-table-column>
          <el-table-column label="仓库 id" width="90">
            <template #default="{ row }">{{ rowNumber(row, 'warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="类型" width="110">
            <template #default="{ row }">{{ outboundKindLabel(rowText(row, 'kind')) }}</template>
          </el-table-column>
          <el-table-column label="原因" min-width="140" show-overflow-tooltip>
            <template #default="{ row }">{{ rowText(row, 'reason') }}</template>
          </el-table-column>
          <el-table-column v-if="costVisible()" label="总成本" width="140" align="right">
            <template #default="{ row }">{{ rowText(row, 'total_cost') }}</template>
          </el-table-column>
          <el-table-column label="状态" width="100">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>
                {{ outboundStatusLabel(rowStatus(row)) }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="140" fixed="right">
            <template #default="{ row }">
              <el-button
                v-if="stockActionEnabled(rowActions(row), 'confirm_stock_outbound', canOperate())"
                link
                type="primary"
                size="small"
                @click="
                  run(
                    () =>
                      confirmStockOutbound(
                        rowText(row, 'outbound_no'),
                        newIdempotencyKey('outbound-confirm'),
                      ),
                    '出库已确认',
                  )
                "
              >
                确认出库
              </el-button>
              <span v-else>—</span>
            </template>
          </el-table-column>
        </el-table>

        <el-table v-else-if="activeTab === 'in-transit'" :data="items" border stripe>
          <el-table-column label="调拨单号" width="170">
            <template #default="{ row }">{{ rowText(row, 'transfer_no') }}</template>
          </el-table-column>
          <el-table-column label="调出仓" width="90">
            <template #default="{ row }">{{ rowNumber(row, 'from_warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="调入仓" width="90">
            <template #default="{ row }">{{ rowNumber(row, 'to_warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="规格 id" width="90">
            <template #default="{ row }">{{ rowNumber(row, 'sku_id') }}</template>
          </el-table-column>
          <el-table-column label="在途（天数）" min-width="180">
            <template #default="{ row }">{{ inTransitText(row) }}</template>
          </el-table-column>
        </el-table>

        <el-table v-else :data="items" border stripe>
          <el-table-column label="仓库 id" width="90">
            <template #default="{ row }">{{ rowNumber(row, 'warehouse_id') }}</template>
          </el-table-column>
          <el-table-column label="月份" width="120">
            <template #default="{ row }">{{ rowText(row, 'month') }}</template>
          </el-table-column>
          <el-table-column label="单据数" width="100" align="right">
            <template #default="{ row }">{{ rowNumber(row, 'doc_count') }}</template>
          </el-table-column>
          <el-table-column label="损耗量（基础单位）" width="160" align="right">
            <template #default="{ row }">{{ rowNumber(row, 'loss_qty_base') }}</template>
          </el-table-column>
          <el-table-column label="损耗金额" width="140" align="right">
            <template #default="{ row }">{{ rowText(row, 'loss_value') }}</template>
          </el-table-column>
        </el-table>

        <div class="pager">
          <el-pagination
            :current-page="page"
            :page-size="PAGE_SIZE"
            :total="total"
            layout="total, prev, pager, next"
            @current-change="changePage"
          />
        </div>
      </template>
    </el-card>
  </div>
</template>

<style scoped>
.m4-page {
  display: flex;
  flex-direction: column;
  gap: 12px;
}

.pager {
  display: flex;
  justify-content: flex-end;
  margin-top: 12px;
}
</style>
