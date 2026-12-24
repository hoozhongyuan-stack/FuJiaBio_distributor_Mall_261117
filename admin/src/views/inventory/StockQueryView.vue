<script setup lang="ts">
/**
 * 库存查询（仓库模块 · 第一批接线）：
 * 按规格编码查询库存余额与最近 50 条流水；仓库切换后前端重算现存/预占/可用/金额汇总。
 * 权限：需同时具备 `cost.view` 与 `price.view`（后端校验）；成本字段按 `can_view_cost` 双条件返回。
 */
import { computed, ref } from 'vue'

import { fetchInventoryStock } from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type { InventoryStockReport } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { formatCent } from '@/utils/money'
import {
  filterStockBalances,
  filterStockMovements,
  movementKindLabel,
  movementSourceText,
  signedQtyText,
  summarizeStock,
  warehouseDisplayName,
} from './stockQuery'

const balanceSkeletonColumns = [
  { span: 180, bar: 78 },
  { span: 90, bar: 50 },
  { span: 90, bar: 50 },
  { span: 90, bar: 50 },
  { span: 120, bar: 64 },
]

const skuCode = ref('')
const appliedSkuCode = ref('')
const warehouse = ref<number | 'all'>('all')
const report = ref<InventoryStockReport | null>(null)
const loading = ref(false)
const forbidden = ref(false)
const errorText = ref('')
const queryError = ref('')

const warehouseId = computed<number | null>(() =>
  warehouse.value === 'all' ? null : warehouse.value,
)
const balances = computed(() =>
  report.value ? filterStockBalances(report.value, warehouseId.value) : [],
)
const movements = computed(() =>
  report.value ? filterStockMovements(report.value, warehouseId.value) : [],
)
const summary = computed(() =>
  report.value ? summarizeStock(report.value, warehouseId.value) : null,
)

async function load(targetCode = appliedSkuCode.value): Promise<void> {
  const code = targetCode.trim()
  if (!code) {
    queryError.value = '请输入规格编码'
    return
  }
  queryError.value = ''
  appliedSkuCode.value = code
  loading.value = true
  forbidden.value = false
  errorText.value = ''
  report.value = null
  warehouse.value = 'all'
  try {
    report.value = await fetchInventoryStock(code)
  } catch (caught) {
    if (caught instanceof ApiError) {
      if (caught.status === 403) {
        forbidden.value = true
        return
      }
      errorText.value = `${caught.message}（${caught.code}）`
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

function search(): void {
  void load(skuCode.value)
}

function reset(): void {
  skuCode.value = ''
  appliedSkuCode.value = ''
  warehouse.value = 'all'
  report.value = null
  forbidden.value = false
  errorText.value = ''
  queryError.value = ''
}
</script>

<template>
  <div class="stock-query-view">
    <PageHeader
      title="库存查询"
      description="按规格编码核对库存余额与流水台账（最近 50 条）；成本金额需 cost.view 且权限组 can_view_cost"
    >
      <template #actions>
        <el-button
          v-if="appliedSkuCode"
          :loading="loading"
          data-test="stock-refresh"
          @click="load(appliedSkuCode)"
        >
          刷新
        </el-button>
      </template>
    </PageHeader>

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">库存查询</span>
        <span class="blockhead__hint">规格编码精确查询；数据范围由后端注入</span>
      </div>

      <el-form class="card-toolbar" inline @submit.prevent="search">
        <el-form-item label="规格编码">
          <el-input
            v-model="skuCode"
            clearable
            placeholder="输入规格编码（sku_code）"
            style="width: 240px"
            data-test="stock-sku-code"
            @keyup.enter="search"
          />
        </el-form-item>
        <el-form-item v-if="report" label="仓库">
          <el-select v-model="warehouse" style="width: 190px" data-test="stock-warehouse">
            <el-option label="全部仓库" value="all" />
            <el-option
              v-for="row in report.balances"
              :key="row.warehouse_id"
              :label="`${row.warehouse_name}（#${row.warehouse_id}）`"
              :value="row.warehouse_id"
            />
          </el-select>
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" data-test="stock-search" @click="search">
            查询
          </el-button>
          <el-button data-test="stock-reset" @click="reset">重置</el-button>
        </el-form-item>
      </el-form>

      <div v-if="queryError" class="card-pad">
        <el-alert type="warning" :closable="false" show-icon :title="queryError" data-test="stock-query-error" />
      </div>

      <div v-if="forbidden || errorText" class="card-pad">
        <el-alert
          v-if="forbidden"
          type="error"
          :closable="false"
          show-icon
          title="无权限查看库存核对（需同时具备 cost.view 与 price.view，且仓库范围非空）"
          data-test="stock-forbidden"
        />
        <el-alert v-else type="error" :closable="false" show-icon :title="errorText" data-test="stock-error" />
      </div>

      <TableSkeleton
        v-if="loading && !report && !forbidden && !errorText"
        :rows="8"
        :columns="balanceSkeletonColumns"
      />

      <div v-else-if="!forbidden && !errorText && !report && !loading" class="card-pad">
        <el-empty data-test="stock-initial">
          <template #description>
            <p>输入规格编码后查询库存余额与流水</p>
            <p class="el-empty__desc">支持按规格编码精确匹配；库存流水返回最近 50 条</p>
          </template>
        </el-empty>
      </div>

      <template v-else-if="report">
        <div v-if="summary" class="card-pad">
          <div class="stock-summary" data-test="stock-summary">
            <div class="summary-item">
              <div class="summary-label">现存总量</div>
              <div class="summary-value num" data-test="stock-on-hand">{{ summary.onHand }}</div>
            </div>
            <div class="summary-item">
              <div class="summary-label">预占</div>
              <div class="summary-value num" data-test="stock-reserved">{{ summary.reserved }}</div>
            </div>
            <div class="summary-item">
              <div class="summary-label">可用量</div>
              <div class="summary-value num" data-test="stock-available">{{ summary.available }}</div>
            </div>
            <div class="summary-item">
              <div class="summary-label">库存金额（元）</div>
              <div class="summary-value num" data-test="stock-cost-value">
                {{ summary.costValueCent === null ? '—' : formatCent(summary.costValueCent) }}
              </div>
            </div>
            <div class="summary-item">
              <div class="summary-label">历史订单数</div>
              <div class="summary-value num" data-test="stock-order-count">{{ summary.salesOrderCount }}</div>
            </div>
          </div>
          <el-alert
            v-if="summary.costValueCent === null"
            type="info"
            :closable="false"
            show-icon
            title="成本金额已隐藏（需权限组 can_view_cost 且具备 cost.view，缺一为 null）"
            data-test="stock-cost-hidden"
          />
        </div>

        <div v-if="balances.length === 0" class="card-pad">
          <el-empty data-test="stock-balances-empty">
            <template #description>
              <p>该规格在所选范围内暂无库存余额</p>
              <p class="el-empty__desc">当前仓库范围没有可用库存记录，可切换仓库或刷新重试</p>
            </template>
            <el-button
              v-if="warehouseId !== null"
              type="primary"
              @click="warehouse = 'all'"
            >
              查看全部仓库
            </el-button>
            <el-button v-else type="primary" :loading="loading" @click="load(appliedSkuCode)">
              刷新
            </el-button>
          </el-empty>
        </div>

        <template v-else>
          <el-table
            :data="balances"
            v-loading="loading"
            row-key="warehouse_id"
            data-test="stock-balances-table"
          >
            <el-table-column label="仓库" min-width="180">
              <template #default="{ row }">{{ row.warehouse_name }}（#{{ row.warehouse_id }}）</template>
            </el-table-column>
            <el-table-column label="现存" min-width="90" align="right">
              <template #default="{ row }"><span class="num">{{ row.on_hand }}</span></template>
            </el-table-column>
            <el-table-column label="预占" min-width="90" align="right">
              <template #default="{ row }"><span class="num">{{ row.reserved }}</span></template>
            </el-table-column>
            <el-table-column label="可用" min-width="90" align="right">
              <template #default="{ row }">
                <span class="num">{{ row.on_hand - row.reserved }}</span>
              </template>
            </el-table-column>
            <el-table-column label="库存金额（元）" min-width="130" align="right">
              <template #default="{ row }">
                <span class="num">{{ row.cost_value_cent === null ? '—' : formatCent(row.cost_value_cent) }}</span>
              </template>
            </el-table-column>
          </el-table>

          <div class="list-pager">
            <span class="pager-note">共 {{ balances.length }} 个仓库 · 规格 {{ report.sku_code }}</span>
          </div>
        </template>
      </template>
    </el-card>

    <el-card v-if="report && !forbidden && !errorText" shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">库存流水</span>
        <span class="blockhead__hint">最近 50 条；按上方仓库切换筛选</span>
      </div>

      <div v-if="movements.length === 0" class="card-pad">
        <el-empty data-test="stock-movements-empty">
          <template #description>
            <p>该规格在所选范围内暂无库存流水</p>
            <p class="el-empty__desc">当前仓库范围没有出入库记录，可切换仓库或刷新重试</p>
          </template>
          <el-button v-if="warehouseId !== null" type="primary" @click="warehouse = 'all'">
            查看全部仓库
          </el-button>
          <el-button v-else type="primary" :loading="loading" @click="load(appliedSkuCode)">
            刷新
          </el-button>
        </el-empty>
      </div>

      <template v-else>
        <el-table
          :data="movements"
          row-key="movement_id"
          data-test="stock-movements-table"
        >
          <el-table-column prop="movement_id" label="流水 id" min-width="90" />
          <el-table-column label="仓库" min-width="180">
            <template #default="{ row }">{{ warehouseDisplayName(report, row.warehouse_id) }}</template>
          </el-table-column>
          <el-table-column label="类型" min-width="130">
            <template #default="{ row }">{{ movementKindLabel(row.kind) }}</template>
          </el-table-column>
          <el-table-column label="数量变动" min-width="110" align="right">
            <template #default="{ row }"><span class="num">{{ signedQtyText(row.qty_delta) }}</span></template>
          </el-table-column>
          <el-table-column label="金额（元）" min-width="120" align="right">
            <template #default="{ row }">
              <span class="num">{{ row.amount_cent === null ? '—' : formatCent(row.amount_cent) }}</span>
            </template>
          </el-table-column>
          <el-table-column label="来源单据" min-width="200">
            <template #default="{ row }">{{ movementSourceText(row) }}</template>
          </el-table-column>
        </el-table>

        <div class="list-pager">
          <span class="pager-note">共 {{ movements.length }} 条流水</span>
        </div>
      </template>
    </el-card>
  </div>
</template>

<style scoped>
.stock-query-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.stock-summary {
  display: grid;
  grid-template-columns: repeat(5, minmax(0, 1fr));
  gap: var(--layout-grid-gap);
}

.summary-item {
  min-width: 0;
  padding: 12px 14px;
  background: var(--color-bg-inset);
  border: 1px solid var(--color-border-subtle);
  border-radius: var(--radius-card);
}

.summary-label {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.summary-value {
  margin-top: 6px;
  color: var(--color-text-primary);
  font-size: var(--font-metric-size);
  font-weight: var(--font-metric-weight);
  line-height: var(--font-metric-line-height);
}

.pager-note {
  margin-right: auto;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

@media (max-width: 1100px) {
  .stock-summary {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }
}
</style>
