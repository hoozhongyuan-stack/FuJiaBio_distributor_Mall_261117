<script setup lang="ts">
/**
 * 跟进记录列表（业务员模块 · 第一批接线）：
 * 只读展示 `GET /sales/follow-ups`；客户 / 业务员下推后端，内容关键词在返回结果内本地筛选。
 */
import { computed, onMounted, reactive, ref } from 'vue'

import { fetchSalesFollowUps } from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type { SalesFollowUp } from '@/api/types'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import {
  buildRecordQuery,
  emptyFollowUpFilters,
  filterFollowUps,
  formatSalesDateTime,
} from './sales'

const skeletonColumns = [
  { span: 160, bar: 74 },
  { span: 100, bar: 52 },
  { span: 100, bar: 52 },
  { span: 320, bar: 96 },
]

const filters = reactive(emptyFollowUpFilters())
const applied = reactive(emptyFollowUpFilters())
const items = ref<SalesFollowUp[]>([])
const loading = ref(false)
const forbidden = ref(false)
const errorText = ref('')

const filtered = computed(() => filterFollowUps(items.value, applied))
const hasActiveFilters = computed(
  () =>
    Boolean(applied.customerId.trim()) ||
    Boolean(applied.salespersonId.trim()) ||
    Boolean(applied.keyword.trim()),
)

async function load(): Promise<void> {
  loading.value = true
  forbidden.value = false
  errorText.value = ''
  try {
    const res = await fetchSalesFollowUps(buildRecordQuery(applied))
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
    keyword: filters.keyword.trim(),
  })
  await load()
}

async function reset(): Promise<void> {
  Object.assign(filters, emptyFollowUpFilters())
  Object.assign(applied, emptyFollowUpFilters())
  await load()
}

onMounted(load)
</script>

<template>
  <div class="sales-view">
    <PageHeader
      title="跟进记录"
      description="业务员文字跟进记录；客户 / 业务员下推后端筛选，内容关键词在返回结果内本地筛选（最近 200 条）"
    >
      <template #actions>
        <el-button :loading="loading" data-test="sales-followups-refresh" @click="load">刷新</el-button>
      </template>
    </PageHeader>

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">跟进记录</span>
        <span class="blockhead__hint">按创建时间倒序；客户/业务员下推后端，内容关键词本地筛选，数据范围由后端注入</span>
      </div>

      <el-form class="card-toolbar" inline @submit.prevent="search">
        <el-form-item label="客户 id">
          <el-input
            v-model="filters.customerId"
            clearable
            placeholder="客户 id"
            style="width: 120px"
            data-test="sales-followups-customer"
          />
        </el-form-item>
        <el-form-item label="业务员 id">
          <el-input
            v-model="filters.salespersonId"
            clearable
            placeholder="业务员 id"
            style="width: 120px"
            data-test="sales-followups-salesperson"
          />
        </el-form-item>
        <el-form-item label="内容">
          <el-input
            v-model="filters.keyword"
            clearable
            placeholder="跟进内容关键词"
            style="width: 200px"
            data-test="sales-followups-keyword"
          />
        </el-form-item>
        <el-form-item>
          <el-button
            type="primary"
            :loading="loading"
            data-test="sales-followups-search"
            @click="search"
          >
            查询
          </el-button>
          <el-button data-test="sales-followups-reset" @click="reset">重置</el-button>
        </el-form-item>
      </el-form>

      <div v-if="forbidden || errorText" class="card-pad">
        <el-alert
          v-if="forbidden"
          type="error"
          :closable="false"
          show-icon
          title="无权限查看跟进记录（需要 sales.edit 授权）"
          data-test="sales-followups-forbidden"
        />
        <el-alert v-else type="error" :closable="false" show-icon :title="errorText" data-test="sales-followups-error" />
      </div>

      <TableSkeleton
        v-if="loading && items.length === 0 && !forbidden && !errorText"
        :rows="8"
        :columns="skeletonColumns"
      />

      <div v-else-if="!forbidden && !errorText && filtered.length === 0" class="card-pad">
        <el-empty data-test="sales-followups-empty">
          <template #description>
            <template v-if="hasActiveFilters">
              <p>没有符合条件的跟进记录</p>
              <p class="el-empty__desc">试试调整客户、业务员或内容关键词</p>
            </template>
            <template v-else>
              <p>暂无跟进记录</p>
              <p class="el-empty__desc">业务员提交文字跟进后会显示在这里</p>
            </template>
          </template>
          <el-button v-if="hasActiveFilters" type="primary" @click="reset">清空筛选条件</el-button>
          <el-button v-else type="primary" :loading="loading" @click="load">刷新</el-button>
        </el-empty>
      </div>

      <template v-else-if="!forbidden && !errorText">
        <el-table
          :data="filtered"
          v-loading="loading"
          row-key="follow_up_id"
          data-test="sales-followups-table"
        >
          <el-table-column label="跟进时间" min-width="170">
            <template #default="{ row }">{{ formatSalesDateTime(row.created_at) }}</template>
          </el-table-column>
          <el-table-column label="业务员" min-width="100">
            <template #default="{ row }">#{{ row.salesperson_id }}</template>
          </el-table-column>
          <el-table-column label="客户" min-width="100">
            <template #default="{ row }">#{{ row.customer_id }}</template>
          </el-table-column>
          <el-table-column prop="content" label="跟进内容" min-width="320" show-overflow-tooltip />
        </el-table>

        <div class="list-pager">
          <span class="pager-note">
            共 {{ filtered.length }} 条跟进记录（后端返回 {{ items.length }} 条，内容关键词本地筛选）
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
