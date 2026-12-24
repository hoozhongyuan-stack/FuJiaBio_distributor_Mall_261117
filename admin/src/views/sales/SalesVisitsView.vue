<script setup lang="ts">
/**
 * 拜访打卡列表（业务员模块 · 第一批接线）：
 * 只读展示 `GET /sales/visits`；客户 / 业务员下推后端，地点关键词在返回结果内本地筛选。
 * 现场照片文件 id 来自打卡记录；预览受 `/files/{id}` 鉴权限制（已在搁置决策 A18 登记）。
 */
import { computed, onMounted, reactive, ref } from 'vue'

import { fetchSalesVisits } from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type { SalesVisit } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import {
  buildRecordQuery,
  emptyVisitFilters,
  filterVisits,
  formatSalesDateTime,
  visitCoordinateText,
  visitLocationText,
} from './sales'

const skeletonColumns = [
  { span: 160, bar: 74 },
  { span: 100, bar: 52 },
  { span: 100, bar: 52 },
  { span: 220, bar: 86 },
  { span: 140, bar: 64 },
  { span: 110, bar: 56 },
]

const filters = reactive(emptyVisitFilters())
const applied = reactive(emptyVisitFilters())
const items = ref<SalesVisit[]>([])
const loading = ref(false)
const forbidden = ref(false)
const errorText = ref('')

const filtered = computed(() => filterVisits(items.value, applied))
const hasActiveFilters = computed(
  () =>
    Boolean(applied.customerId.trim()) ||
    Boolean(applied.salespersonId.trim()) ||
    Boolean(applied.address.trim()),
)

async function load(): Promise<void> {
  loading.value = true
  forbidden.value = false
  errorText.value = ''
  try {
    const res = await fetchSalesVisits(buildRecordQuery(applied))
    items.value = res.items
  } catch (caught) {
    items.value = []
    if (caught instanceof ApiError && caught.status === 403) {
      forbidden.value = true
      return
    }
    if (caught instanceof ApiError) {
      errorText.value = `${caught.message}（${caught.code}）`
      return
    }
    throw caught
  } finally {
    loading.value = false
  }
}

async function search(): Promise<void> {
  Object.assign(applied, {
    customerId: filters.customerId.trim(),
    salespersonId: filters.salespersonId.trim(),
    address: filters.address.trim(),
  })
  await load()
}

async function reset(): Promise<void> {
  Object.assign(filters, emptyVisitFilters())
  Object.assign(applied, emptyVisitFilters())
  await load()
}

onMounted(load)
</script>

<template>
  <div class="sales-view">
    <PageHeader
      title="拜访打卡"
      description="业务员现场打卡记录；客户 / 业务员下推后端筛选，地点关键词在返回结果内本地筛选（最近 200 条）"
    >
      <template #actions>
        <el-button :loading="loading" data-test="sales-visits-refresh" @click="load">刷新</el-button>
      </template>
    </PageHeader>

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">打卡记录</span>
        <span class="blockhead__hint">按打卡时间倒序；客户/业务员下推后端，地点关键词本地筛选，数据范围由后端注入</span>
      </div>

      <el-form class="card-toolbar" inline @submit.prevent="search">
        <el-form-item label="客户 id">
          <el-input
            v-model="filters.customerId"
            clearable
            placeholder="客户 id"
            style="width: 120px"
            data-test="sales-visits-customer"
          />
        </el-form-item>
        <el-form-item label="业务员 id">
          <el-input
            v-model="filters.salespersonId"
            clearable
            placeholder="业务员 id"
            style="width: 120px"
            data-test="sales-visits-salesperson"
          />
        </el-form-item>
        <el-form-item label="地点">
          <el-input
            v-model="filters.address"
            clearable
            placeholder="地址关键词 / 坐标"
            style="width: 200px"
            data-test="sales-visits-address"
          />
        </el-form-item>
        <el-form-item>
          <el-button type="primary" :loading="loading" data-test="sales-visits-search" @click="search">
            查询
          </el-button>
          <el-button data-test="sales-visits-reset" @click="reset">重置</el-button>
        </el-form-item>
      </el-form>

      <div v-if="forbidden || errorText" class="card-pad">
        <el-alert
          v-if="forbidden"
          type="error"
          :closable="false"
          show-icon
          title="无权限查看拜访打卡（需要 sales.edit 授权）"
          data-test="sales-visits-forbidden"
        />
        <el-alert v-else type="error" :closable="false" show-icon :title="errorText" data-test="sales-visits-error" />
      </div>

      <TableSkeleton
        v-if="loading && items.length === 0 && !forbidden && !errorText"
        :rows="8"
        :columns="skeletonColumns"
      />

      <div v-else-if="!forbidden && !errorText && filtered.length === 0" class="card-pad">
        <el-empty data-test="sales-visits-empty">
          <template #description>
            <template v-if="hasActiveFilters">
              <p>没有符合条件的打卡记录</p>
              <p class="el-empty__desc">试试调整客户、业务员或地点筛选</p>
            </template>
            <template v-else>
              <p>暂无拜访打卡记录</p>
              <p class="el-empty__desc">业务员现场打卡后会显示在这里</p>
            </template>
          </template>
          <el-button v-if="hasActiveFilters" type="primary" @click="reset">清空筛选条件</el-button>
          <el-button v-else type="primary" :loading="loading" @click="load">刷新</el-button>
        </el-empty>
      </div>

      <template v-else-if="!forbidden && !errorText">
        <el-table :data="filtered" v-loading="loading" row-key="visit_id" data-test="sales-visits-table">
          <el-table-column label="打卡时间" min-width="170">
            <template #default="{ row }">{{ formatSalesDateTime(row.checked_in_at) }}</template>
          </el-table-column>
          <el-table-column label="业务员" min-width="100">
            <template #default="{ row }">#{{ row.salesperson_id }}</template>
          </el-table-column>
          <el-table-column label="客户" min-width="100">
            <template #default="{ row }">#{{ row.customer_id }}</template>
          </el-table-column>
          <el-table-column label="地点" min-width="220" show-overflow-tooltip>
            <template #default="{ row }">{{ visitLocationText(row) }}</template>
          </el-table-column>
          <el-table-column label="坐标" min-width="160">
            <template #default="{ row }">{{ visitCoordinateText(row) }}</template>
          </el-table-column>
          <el-table-column label="现场照片" min-width="120">
            <template #default="{ row }">文件 #{{ row.photo_file_id }}</template>
          </el-table-column>
        </el-table>

        <div class="list-pager">
          <span class="pager-note">
            共 {{ filtered.length }} 条打卡记录（后端返回 {{ items.length }} 条，地点关键词本地筛选）
          </span>
        </div>
      </template>
    </el-card>
  </div>
</template>

<style scoped>
.sales-view {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.pager-note {
  margin-right: auto;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}
</style>
