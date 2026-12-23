<script setup lang="ts">
withDefaults(defineProps<{ name: string; size?: number }>(), { size: 19 })

/** 14 个一级模块线性图标 + 侧栏 chevron，path 手抄自设计稿 `pc-admin.html` 第 21–35 行。 */
const paths: Record<string, string> = {
  工作台: 'M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z',
  商品: 'M3 7l9-5 9 5v10l-9 5-9-5zM3 7l9 5 9-5M12 12v10M8 5l8 5',
  客户: 'M15 21v-2a5 5 0 00-5-5H7a5 5 0 00-5 5v2M8.5 3a4 4 0 100 8 4 4 0 100-8M16 3a4 4 0 010 8M18 14q4 1 4 7',
  业务员:
    'M8 11a4 4 0 108 0 4 4 0 10-8 0M7 20q0-5 5-5t5 5M5 3h14q2 0 2 2v14q0 2-2 2H5q-2 0-2-2V5q0-2 2-2z',
  采购: 'M2 3h3l3 13h11l3-10H6M9 19a1.25 1.25 0 100 2.5 1.25 1.25 0 100-2.5M18 19a1.25 1.25 0 100 2.5 1.25 1.25 0 100-2.5',
  仓库: 'M2 21V8l10-6 10 6v13H2M6 21V10h12v11M6 14h12M6 18h12',
  订单: 'M6 5H4v16h16V5h-3M8 3h8v4H8zM8 11h8M8 15h6',
  配送员:
    'M2 17V5h13v12H8M15 9h4l3 4v4h-1M5 15a3 3 0 100 6 3 3 0 100-6M18 15a3 3 0 100 6 3 3 0 100-6',
  财务: 'M20 8V5H5a3 3 0 00-3 3v10q0 2 2 2h17V9H5M21 12h-6v5h6M5 5l11-3 1 3',
  数据: 'M3 3v18h18M8 16v-5M13 16V5M18 16V8',
  店铺: 'M3 11v10h18V11M5 3h14l3 7q-2 5-6 1-4 4-8 0-4 4-6-1zM9 21v-6h6v6',
  营销: 'M3 10l16-6v16L3 14zM6 16l2 5h4l-1-4M22 10v4',
  素材: 'M3 3h18v18H3zM3 17l6-6 5 5 3-3 4 4M15 7a1.4 1.4 0 100 2.8 1.4 1.4 0 100-2.8',
  设置: 'M10 2h4l1 3 3-1 3 4-2 3v2l2 3-3 4-3-1-1 3h-4l-1-3-3 1-3-4 2-3v-2L3 8l3-4 3 1zM8.5 12a3.5 3.5 0 107 0 3.5 3.5 0 10-7 0',
  more: 'M9 6l6 6-6 6',
}
</script>

<template>
  <svg
    :width="size"
    :height="size"
    viewBox="0 0 24 24"
    fill="none"
    stroke="currentColor"
    stroke-linecap="round"
    stroke-linejoin="round"
    stroke-width="1.75"
    aria-hidden="true"
  >
    <path :d="paths[name] ?? ''" />
  </svg>
</template>
