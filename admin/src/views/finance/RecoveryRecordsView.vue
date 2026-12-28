<script setup lang="ts">
/**
 * B5-2 回收记录（S12，finance.recovery.view）：只读列表 + 详情抽屉，
 * 单价为签收时快照；金额统一走 utils/money.ts。
 */
import { onMounted, ref } from 'vue'
import { ElMessage } from 'element-plus'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { fetchRecoveryRecord, fetchRecoveryRecords } from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type { RecoveryRecordRow } from '@/api/types'
import { formatCent } from '@/utils/money'
import { describeActionError } from '@/views/m4/common'
import {
  recoveryAmountText,
  recoveryRecordsEmptyText,
  recoveryRecordsForbiddenText,
} from './finance'

const PAGE_SIZE = 20

const financeSkeletonColumns = [
  { span: 170, bar: 72 },
  { span: 150, bar: 58 },
  { span: 160, bar: 60 },
  { span: 80, bar: 46 },
  { span: 110, bar: 52 },
  { span: 100, bar: 48 },
  { span: 130, bar: 56 },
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
const rows = ref<RecoveryRecordRow[]>([])
const total = ref(0)
const page = ref(1)

const detailVisible = ref(false)
const detailLoading = ref(false)
const detail = ref<RecoveryRecordRow | null>(null)

async function load(): Promise<void> {
  loading.value = true
  forbidden.value = ''
  error.value = ''
  try {
    const data = await fetchRecoveryRecords({ page: page.value, page_size: PAGE_SIZE })
    rows.value = data.items
    total.value = data.meta.total
  } catch (caught) {
    const failure = describeActionError(caught, recoveryRecordsForbiddenText())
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

async function openDetail(row: RecoveryRecordRow): Promise<void> {
  detailVisible.value = true
  detailLoading.value = true
  detail.value = null
  try {
    detail.value = await fetchRecoveryRecord(row.recovery_item_id)
  } catch (caught) {
    ElMessage.warning(describeActionError(caught, recoveryRecordsForbiddenText()).message)
    detailVisible.value = false
  } finally {
    detailLoading.value = false
  }
}

onMounted(load)
</script>

<template>
  <div class="m4-page">
    <PageHeader title="回收记录" description="签收回收（瓶箱/容器）的只读台账；单价为签收时快照，金额单位为元" />

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">回收记录</span>
        <span class="blockhead__hint">只读：本页不提供登记或冲销入口</span>
      </div>

      <TableSkeleton v-if="loading && rows.length === 0" :rows="8" :columns="financeSkeletonColumns" />
      <el-alert v-else-if="forbidden" type="error" :closable="false" show-icon :title="forbidden" />
      <el-alert v-else-if="error" type="error" :closable="false" show-icon :title="error">
        <el-button size="small" type="primary" plain :loading="loading" data-test="retry" @click="load">重新加载</el-button>
      </el-alert>
      <el-empty v-else-if="rows.length === 0" :description="recoveryRecordsEmptyText()">
        <el-button type="primary" :loading="loading" data-test="refresh" @click="load">刷新</el-button>
      </el-empty>
      <template v-else>
        <el-table :data="rows" v-loading="loading" row-key="recovery_item_id" data-test="recovery-records-table">
          <el-table-column prop="order_no" label="订单号" width="170" show-overflow-tooltip />
          <el-table-column prop="customer_name" label="客户" min-width="150" show-overflow-tooltip />
          <el-table-column prop="product_name" label="回收品" min-width="160" show-overflow-tooltip />
          <el-table-column prop="unit_name" label="单位" width="80" />
          <el-table-column label="单价" width="110" align="right">
            <template #default="{ row }">{{ formatCent(row.unit_price_cent) }}</template>
          </el-table-column>
          <el-table-column prop="qty" label="数量" width="100" align="right" />
          <el-table-column label="金额" width="130" align="right">
            <template #default="{ row }"><strong>{{ recoveryAmountText(row) }}</strong></template>
          </el-table-column>
          <el-table-column label="签收时间" width="170">
            <template #default="{ row }">{{ row.signed_at?.replace('T', ' ').slice(0, 16) || '—' }}</template>
          </el-table-column>
          <el-table-column label="操作" width="110" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" data-test="open-recovery" @click="openDetail(row)">详情</el-button>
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

    <el-drawer v-model="detailVisible" title="回收记录详情" size="520px">
      <TableSkeleton v-if="detailLoading" :rows="10" :columns="detailSkeletonColumns" />
      <el-descriptions v-else-if="detail" :column="1" border size="small" data-test="recovery-detail">
        <el-descriptions-item label="明细 id">{{ detail.recovery_item_id }}</el-descriptions-item>
        <el-descriptions-item label="签收 id">{{ detail.sign_id }}</el-descriptions-item>
        <el-descriptions-item label="订单号">{{ detail.order_no }}</el-descriptions-item>
        <el-descriptions-item label="订单状态">{{ detail.order_status }}</el-descriptions-item>
        <el-descriptions-item label="客户">{{ detail.customer_name }}（#{{ detail.customer_id }}）</el-descriptions-item>
        <el-descriptions-item label="回收品">{{ detail.product_name }}</el-descriptions-item>
        <el-descriptions-item label="单位">{{ detail.unit_name }}</el-descriptions-item>
        <el-descriptions-item label="单价">{{ formatCent(detail.unit_price_cent) }}</el-descriptions-item>
        <el-descriptions-item label="数量">{{ detail.qty }}</el-descriptions-item>
        <el-descriptions-item label="金额"><strong>{{ recoveryAmountText(detail) }}</strong></el-descriptions-item>
        <el-descriptions-item label="签收时间">{{ detail.signed_at?.replace('T', ' ') || '—' }}</el-descriptions-item>
        <el-descriptions-item label="入库仓 id">{{ detail.warehouse_id }}</el-descriptions-item>
      </el-descriptions>
    </el-drawer>
  </div>
</template>
