<script setup lang="ts">
/**
 * B5-4 操作日志（S18，audit.view）：列表省略 before/after 载荷，
 * 仅详情抽屉拉取带脱敏载荷的完整记录；列表无写入口；403 有兜底提示。
 */
import { onMounted, ref } from 'vue'
import { ElMessage } from 'element-plus'
import PageHeader from '@/components/layout/PageHeader.vue'
import TableSkeleton from '@/components/TableSkeleton.vue'
import { fetchAuditLog, fetchAuditLogs } from '@/api/endpoints'
import { ApiError } from '@/api/http'
import type { AuditLog } from '@/api/types'
import { describeActionError } from '@/views/m4/common'

const PAGE_SIZE = 20
const FORBIDDEN_TEXT = '无操作日志查看权限（需要 audit.view）'

const auditSkeletonColumns = [
  { span: 170, bar: 72 },
  { span: 140, bar: 58 },
  { span: 220, bar: 76 },
  { span: 130, bar: 56 },
  { span: 100, bar: 48 },
  { span: 90, bar: 46 },
  { span: 110, bar: 48 },
]
const detailSkeletonColumns = [
  { span: 220, bar: 72 },
  { span: 260, bar: 64 },
]

const loading = ref(false)
const forbidden = ref('')
const error = ref('')
const rows = ref<AuditLog[]>([])
const total = ref(0)
const page = ref(1)

const filters = ref({ action: '', objectType: '', result: '' as '' | 'ok' | 'failed' })

const detailVisible = ref(false)
const detailLoading = ref(false)
const detail = ref<AuditLog | null>(null)

function describeError(caught: unknown) {
  return describeActionError(caught, FORBIDDEN_TEXT)
}

async function load(): Promise<void> {
  loading.value = true
  forbidden.value = ''
  error.value = ''
  try {
    const data = await fetchAuditLogs({
      page: page.value,
      page_size: PAGE_SIZE,
      action: filters.value.action.trim() || undefined,
      object_type: filters.value.objectType.trim() || undefined,
      result: filters.value.result || undefined,
    })
    rows.value = data.items
    total.value = data.meta.total
  } catch (caught) {
    const failure = describeError(caught)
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

async function search(): Promise<void> {
  page.value = 1
  await load()
}

async function resetFilters(): Promise<void> {
  filters.value = { action: '', objectType: '', result: '' }
  await search()
}

async function changePage(next: number): Promise<void> {
  page.value = next
  await load()
}

async function openDetail(row: AuditLog): Promise<void> {
  detailVisible.value = true
  detailLoading.value = true
  detail.value = null
  try {
    detail.value = await fetchAuditLog(row.id)
  } catch (caught) {
    ElMessage.warning(describeError(caught).message)
    detailVisible.value = false
  } finally {
    detailLoading.value = false
  }
}

function payloadText(value: unknown): string {
  if (value === null || value === undefined) return '—'
  try {
    return JSON.stringify(value, null, 2)
  } catch {
    return String(value)
  }
}

onMounted(load)
</script>

<template>
  <div class="m4-page">
    <PageHeader title="操作日志" description="只读审计流水；默认近 30 天窗口，列表不带变更载荷，详情才展示脱敏后的 before/after" />

    <el-card shadow="never" class="list-card">
      <div class="card-toolbar">
        <el-form :model="filters" inline>
          <el-form-item label="动作">
            <el-input v-model="filters.action" clearable placeholder="如 order.confirmed" style="width: 180px" />
          </el-form-item>
          <el-form-item label="对象类型">
            <el-input v-model="filters.objectType" clearable placeholder="如 order" style="width: 150px" />
          </el-form-item>
          <el-form-item label="结果">
            <el-select v-model="filters.result" clearable placeholder="全部" style="width: 120px">
              <el-option label="成功" value="ok" />
              <el-option label="失败" value="failed" />
            </el-select>
          </el-form-item>
          <el-form-item>
            <el-button type="primary" data-test="search" @click="search">查询</el-button>
            <el-button @click="resetFilters">清空筛选</el-button>
          </el-form-item>
        </el-form>
      </div>

      <TableSkeleton v-if="loading && rows.length === 0" :rows="8" :columns="auditSkeletonColumns" />
      <el-alert v-else-if="forbidden" type="error" :closable="false" show-icon :title="forbidden" />
      <el-alert v-else-if="error" type="error" :closable="false" show-icon :title="error">
        <el-button size="small" type="primary" plain :loading="loading" data-test="retry" @click="load">重新加载</el-button>
      </el-alert>
      <el-empty v-else-if="rows.length === 0" description="暂无操作日志">
        <el-button type="primary" :loading="loading" data-test="refresh" @click="load">刷新</el-button>
      </el-empty>
      <template v-else>
        <el-table :data="rows" v-loading="loading" row-key="id" data-test="audit-logs-table">
          <el-table-column label="时间" width="170">
            <template #default="{ row }">{{ row.created_at?.replace('T', ' ').slice(0, 16) || '—' }}</template>
          </el-table-column>
          <el-table-column prop="actor_identity" label="操作人" width="140" show-overflow-tooltip>
            <template #default="{ row }">{{ row.actor_identity || `#${row.actor_user_id ?? '—'}` }}</template>
          </el-table-column>
          <el-table-column prop="action" label="动作" min-width="220" show-overflow-tooltip />
          <el-table-column prop="object_type" label="对象" width="130" show-overflow-tooltip />
          <el-table-column label="对象 id" width="100">
            <template #default="{ row }">{{ row.object_id ?? '—' }}</template>
          </el-table-column>
          <el-table-column label="结果" width="90">
            <template #default="{ row }">
              <el-tag size="small" disable-transitions :type="row.result === 'ok' ? 'success' : 'danger'">
                {{ row.result === 'ok' ? '成功' : '失败' }}
              </el-tag>
            </template>
          </el-table-column>
          <el-table-column label="操作" width="110" fixed="right">
            <template #default="{ row }">
              <el-button link type="primary" size="small" data-test="open-audit" @click="openDetail(row)">详情</el-button>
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

    <el-drawer v-model="detailVisible" title="操作日志详情" size="640px">
      <TableSkeleton v-if="detailLoading" :rows="10" :columns="detailSkeletonColumns" />
      <template v-else-if="detail">
        <el-descriptions :column="1" border size="small" data-test="audit-detail">
          <el-descriptions-item label="日志 id">{{ detail.id }}</el-descriptions-item>
          <el-descriptions-item label="时间">{{ detail.created_at?.replace('T', ' ') || '—' }}</el-descriptions-item>
          <el-descriptions-item label="操作人">{{ detail.actor_identity || `#${detail.actor_user_id ?? '—'}` }}</el-descriptions-item>
          <el-descriptions-item label="动作">{{ detail.action }}</el-descriptions-item>
          <el-descriptions-item label="对象">{{ detail.object_type }} {{ detail.object_id ?? '' }}</el-descriptions-item>
          <el-descriptions-item label="结果">{{ detail.result === 'ok' ? '成功' : '失败' }}</el-descriptions-item>
          <el-descriptions-item label="request_id">{{ detail.request_id || '—' }}</el-descriptions-item>
        </el-descriptions>
        <div class="payload-grid">
          <div class="payload-box">
            <div class="payload-box__title">变更前（before_data，已脱敏）</div>
            <pre class="payload-pre">{{ payloadText(detail.before_data) }}</pre>
          </div>
          <div class="payload-box">
            <div class="payload-box__title">变更后（after_data，已脱敏）</div>
            <pre class="payload-pre">{{ payloadText(detail.after_data) }}</pre>
          </div>
        </div>
      </template>
    </el-drawer>
  </div>
</template>

<style scoped>
.payload-grid {
  display: grid;
  grid-template-columns: 1fr;
  gap: 16px;
  margin-top: 16px;
}

.payload-box__title {
  font-size: 13px;
  color: var(--color-text-secondary);
  margin-bottom: 6px;
}

.payload-pre {
  margin: 0;
  padding: 12px;
  background: var(--color-bg-subtle);
  border: 1px solid var(--color-border-subtle);
  border-radius: 6px;
  font-size: 12px;
  line-height: 1.5;
  white-space: pre-wrap;
  word-break: break-all;
  max-height: 320px;
  overflow: auto;
}
</style>
