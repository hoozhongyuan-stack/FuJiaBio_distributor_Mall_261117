<script setup lang="ts">
/**
 * B5-3 差异核对登记（S11，finance.variance.view）：只读列表 + 详情抽屉。
 * 成本金额按 cost.view + can_view_cost 双条件返回，缺一为 null（展示「—」）。
 */
import { onMounted, ref } from 'vue'
import { ElMessage } from 'element-plus'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { fetchVarianceRegister, fetchVarianceRegisterRow } from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type { VarianceRegisterRow } from '@/api/types'
import { describeActionError } from '@/views/m4/common'
import {
  varianceAmountText,
  varianceKindLabel,
  varianceRegisterEmptyText,
  varianceRegisterForbiddenText,
} from './finance'

const PAGE_SIZE = 20

const financeSkeletonColumns = [
  { span: 170, bar: 72 },
  { span: 90, bar: 48 },
  { span: 160, bar: 60 },
  { span: 150, bar: 56 },
  { span: 90, bar: 48 },
  { span: 130, bar: 56 },
  { span: 160, bar: 58 },
  { span: 170, bar: 60 },
  { span: 110, bar: 48 },
]
const detailSkeletonColumns = [
  { span: 220, bar: 72 },
  { span: 260, bar: 64 },
]

const loading = ref(false)
const forbidden = ref('')
const error = ref('')
const rows = ref<VarianceRegisterRow[]>([])
const total = ref(0)
const page = ref(1)

const detailVisible = ref(false)
const detailLoading = ref(false)
const detail = ref<VarianceRegisterRow | null>(null)

async function load(): Promise<void> {
  loading.value = true
  forbidden.value = ''
  error.value = ''
  try {
    const data = await fetchVarianceRegister({ page: page.value, page_size: PAGE_SIZE })
    rows.value = data.items
    total.value = data.meta.total
  } catch (caught) {
    const failure = describeActionError(caught, varianceRegisterForbiddenText())
    rows.value = []
    total.value = 0
    if (failure.kind === 'forbidden') {
      forbidden.value = failure.message
    } else if (caught instanceof ApiError) {
      error.value = `${failure.message}（request_id：${caught.requestId}）`
    } else {
      error.value = failure.message
    }
  } finally {
    loading.value = false
  }
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
}

async function openDetail(row: VarianceRegisterRow): Promise<void> {
  detailVisible.value = true
  detailLoading.value = true
  detail.value = null
  try {
    detail.value = await fetchVarianceRegisterRow(row.variance_id)
  } catch (caught) {
    ElMessage.warning(describeActionError(caught, varianceRegisterForbiddenText()).message)
    detailVisible.value = false
  } finally {
    detailLoading.value = false
  }
}

onMounted(load)
</script>

<template>
  <div class="m4-page">
    <PageHeader title="差异核对登记" description="损耗 / 退货的只读差异台账；成本金额按权限双条件返回，无权限时展示「—」" />

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">差异登记</span>
        <span class="blockhead__hint">只读：本页不提供核销或调整入口</span>
      </div>

      <TableSkeleton v-if="loading && rows.length === 0" :rows="8" :columns="financeSkeletonColumns" />
      <el-alert v-else-if="forbidden" type="error" :closable="false" show-icon :title="forbidden" />
      <el-alert v-else-if="error" type="error" :closable="false" show-icon :title="error">
        <el-button size="small" type="primary" plain :loading="loading" data-test="retry" @click="load">重新加载</el-button>
      </el-alert>
      <el-empty v-else-if="rows.length === 0" :description="varianceRegisterEmptyText()">
        <el-button type="primary" :loading="loading" data-test="refresh" @click="load">刷新</el-button>
      </el-empty>
      <template v-else>
        <el-table :data="rows" v-loading="loading" row-key="variance_id" data-test="variance-register-table">
          <el-table-column prop="transfer_no" label="调拨单号" width="170" show-overflow-tooltip />
          <el-table-column label="类型" width="90">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions>{{ varianceKindLabel(row.kind) }}</el-tag>
            </template>
          </el-table-column>
          <el-table-column prop="product_name" label="商品" min-width="160" show-overflow-tooltip />
          <el-table-column prop="sku_code" label="规格编码" width="150" show-overflow-tooltip />
          <el-table-column prop="qty" label="数量" width="90" align="right" />
          <el-table-column label="成本金额" width="130" align="right">
            <template #default="{ row }"><strong>{{ varianceAmountText(row) }}</strong></template>
          </el-table-column>
          <el-table-column prop="reason" label="原因" min-width="160" show-overflow-tooltip />
          <el-table-column label="登记时间" width="170">
            <template #default="{ row }">{{ row.created_at?.replace('T', ' ').slice(0, 16) || '—' }}</template>
          </el-table-column>
          <el-table-column label="操作" width="110" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" data-test="open-variance" @click="openDetail(row)">详情</el-button>
            </template>
          </el-table-column>
        </el-table>
        <div class="list-pager">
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

    <el-drawer v-model="detailVisible" title="差异核对登记详情" size="560px">
      <TableSkeleton v-if="detailLoading" :rows="12" :columns="detailSkeletonColumns" />
      <el-descriptions v-else-if="detail" :column="1" border size="small" data-test="variance-detail">
        <el-descriptions-item label="差异 id">{{ detail.variance_id }}</el-descriptions-item>
        <el-descriptions-item label="调拨单号">{{ detail.transfer_no }}</el-descriptions-item>
        <el-descriptions-item label="类型">{{ varianceKindLabel(detail.kind) }}</el-descriptions-item>
        <el-descriptions-item label="商品">{{ detail.product_name }}</el-descriptions-item>
        <el-descriptions-item label="规格编码">{{ detail.sku_code }}</el-descriptions-item>
        <el-descriptions-item label="数量">{{ detail.qty }}</el-descriptions-item>
        <el-descriptions-item label="成本金额">{{ varianceAmountText(detail) }}</el-descriptions-item>
        <el-descriptions-item label="原因">{{ detail.reason || '—' }}</el-descriptions-item>
        <el-descriptions-item label="红冲单号">{{ detail.reverse_transfer_no || '—' }}</el-descriptions-item>
        <el-descriptions-item label="出库单号">{{ detail.outbound_no || '—' }}</el-descriptions-item>
        <el-descriptions-item label="调出仓 id">{{ detail.from_warehouse_id }}</el-descriptions-item>
        <el-descriptions-item label="调入仓 id">{{ detail.to_warehouse_id }}</el-descriptions-item>
        <el-descriptions-item label="登记时间">{{ detail.created_at?.replace('T', ' ') || '—' }}</el-descriptions-item>
      </el-descriptions>
    </el-drawer>
  </div>
</template>
