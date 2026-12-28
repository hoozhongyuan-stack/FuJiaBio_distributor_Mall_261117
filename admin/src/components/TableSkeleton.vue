<script setup lang="ts">
/**
 * PC 表格骨架：表头 40px + 每行 44px，与真实 el-table 行高/列结构对齐。
 * 骨架块走 tokens.css 的 `.skeleton` 基类（--skeleton-base、1100ms opacity 呼吸、减弱动态静止）。
 */
interface SkeletonColumn {
  /** 列宽比例（与真实列宽同比例；渲染为 minmax(0, span fr)） */
  span: number
  /** 占位条宽度（%） */
  bar?: number
}

withDefaults(
  defineProps<{
    columns: SkeletonColumn[]
    rows?: number
  }>(),
  { rows: 8 },
)
</script>

<template>
  <div
    class="table-skeleton"
    role="status"
    aria-label="加载中"
    :style="{ '--ts-cols': columns.map((col) => `minmax(0, ${col.span}fr)`).join(' ') }"
  >
    <div class="table-skeleton__head">
      <div v-for="(col, index) in columns" :key="`h-${index}`" class="table-skeleton__cell">
        <span
          class="skeleton table-skeleton__bar table-skeleton__bar--head"
          :style="{ width: `${Math.max(28, Math.round((col.bar ?? 60) * 0.65))}%` }"
        />
      </div>
    </div>
    <div v-for="row in rows" :key="`r-${row}`" class="table-skeleton__row">
      <div v-for="(col, index) in columns" :key="`c-${row}-${index}`" class="table-skeleton__cell">
        <span class="skeleton table-skeleton__bar" :style="{ width: `${col.bar ?? 60}%` }" />
      </div>
    </div>
  </div>
</template>

<style scoped>
.table-skeleton {
  width: 100%;
}

.table-skeleton__head,
.table-skeleton__row {
  display: grid;
  grid-template-columns: var(--ts-cols);
  align-items: center;
  box-sizing: border-box;
}

.table-skeleton__head {
  height: var(--table-header-height);
  background: var(--color-table-header-bg);
  box-shadow: inset 0 -1px 0 var(--color-table-divider);
}

.table-skeleton__row {
  height: var(--table-row-height);
  box-shadow: inset 0 -1px 0 var(--color-table-divider);
}

.table-skeleton__cell {
  padding: 0 var(--table-cell-padding-x);
  min-width: 0;
  box-sizing: border-box;
}

.table-skeleton__cell:first-child {
  padding-left: var(--table-cell-padding-x-edge);
}

.table-skeleton__cell:last-child {
  padding-right: var(--table-cell-padding-x-edge);
}

.table-skeleton__bar {
  display: block;
  height: 14px;
  max-width: 100%;
}

.table-skeleton__bar--head {
  height: 12px;
}
</style>
