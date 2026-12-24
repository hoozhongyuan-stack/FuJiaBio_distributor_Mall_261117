<script setup lang="ts">
/**
 * 设置 → 单据编号规则（S5）：静态只读页。
 *
 * 数据源为前端常量表 `documentNumbers.ts`；不新增端点、无保存按钮。
 * 规则实体见 `migrations/0001_init.sql` 的 `document_sequence` 与 `next_document_no`。
 */
import { computed, ref } from 'vue'

import PageHeader from '@/components/layout/PageHeader.vue'

import {
  DOCUMENT_NUMBER_DEFAULT_DIGITS,
  DOCUMENT_NUMBER_READONLY_NOTICE,
  DOCUMENT_NUMBER_RECYCLE_NOTE,
  DOCUMENT_NUMBER_RULES,
  DOCUMENT_NUMBER_TIMING,
} from './documentNumbers'

const PAGE_SIZE = 10

const page = ref(1)
const pageSize = ref(PAGE_SIZE)
const pagedRules = computed(() => {
  const start = (page.value - 1) * pageSize.value
  return DOCUMENT_NUMBER_RULES.slice(start, start + pageSize.value)
})

function changePageSize(next: number): void {
  pageSize.value = next
  page.value = 1
}
</script>

<template>
  <div class="document-numbers">
    <PageHeader
      title="单据编号规则"
      description="只读展示各单据单号前缀、示例号、位数与取号时机"
    />

    <el-alert
      type="warning"
      :closable="false"
      show-icon
      :title="DOCUMENT_NUMBER_READONLY_NOTICE"
      data-test="doc-no-readonly-notice"
    />

    <el-card shadow="never" class="list-card">
      <div class="blockhead">
        <span class="blockhead__title">编号规则一览</span>
        <span class="blockhead__hint">
          格式：前缀（2 位大写字母）+ 业务日期（YYYYMMDD）+ 流水号（默认
          {{ DOCUMENT_NUMBER_DEFAULT_DIGITS }} 位）
        </span>
      </div>

      <div class="card-pad doc-no-meta" data-test="doc-no-meta">
        <span>取号时机：{{ DOCUMENT_NUMBER_TIMING }}</span>
        <span>口径：{{ DOCUMENT_NUMBER_RECYCLE_NOTE }}（C23），超过 9999 自然扩位不截断</span>
      </div>

      <div class="doc-no-table-wrap">
        <el-table
          :data="pagedRules"
          row-key="document"
          data-test="doc-no-table"
        >
          <el-table-column prop="document" label="单据" min-width="190" />
          <el-table-column label="prefix（中文说明）" min-width="150">
            <template #default="{ row }">
              <div class="doc-no-prefix-cell">
                <span class="mono doc-no-prefix">{{ row.prefix }}</span>
                <span class="doc-no-prefix-label">{{ row.prefixMeaning }}</span>
              </div>
            </template>
          </el-table-column>
          <el-table-column label="示例号" min-width="190">
            <template #default="{ row }">
              <span class="mono num">{{ row.example }}</span>
            </template>
          </el-table-column>
          <el-table-column label="位数" min-width="90" align="right">
            <template #default="{ row }">
              <span class="num">{{ row.digits }}</span>
            </template>
          </el-table-column>
          <el-table-column prop="timing" label="取号时机" min-width="150" />
        </el-table>
      </div>

      <div class="list-pager" data-test="doc-no-pager">
        <el-pagination
          v-model:current-page="page"
          :page-size="pageSize"
          :total="DOCUMENT_NUMBER_RULES.length"
          :page-sizes="[10, 20, 50]"
          layout="total, sizes, prev, pager, next"
          @size-change="changePageSize"
        />
      </div>
    </el-card>
  </div>
</template>

<style scoped>
.document-numbers {
  display: flex;
  flex-direction: column;
  gap: var(--layout-section-gap);
}

.doc-no-meta {
  flex-direction: row;
  flex-wrap: wrap;
  gap: 8px 16px;
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}

.doc-no-table-wrap {
  max-height: 520px;
  overflow: auto;
}

/* 表头吸顶：滚动时保持列标题可见 */
.doc-no-table-wrap :deep(.el-table__header-wrapper) {
  position: sticky;
  top: 0;
  z-index: 2;
  background: var(--color-table-header-bg);
}

.doc-no-prefix-cell {
  display: flex;
  align-items: center;
  gap: 8px;
}

.doc-no-prefix {
  font-weight: var(--font-weight-semibold);
  color: var(--color-text-primary);
}

.doc-no-prefix-label {
  color: var(--color-text-secondary);
  font-size: var(--font-caption-size);
  line-height: var(--font-caption-line-height);
}
</style>
