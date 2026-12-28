<script setup lang="ts">
/** 配送员单元格：未分配时显示「待分配」，有责任人时姓名 + 电话。 */
defineProps<{
  name: string | null | undefined
  phone?: string | null | undefined
}>()
</script>

<template>
  <span v-if="name" class="courier">
    <span>{{ name }}</span>
    <span v-if="phone" class="phone">{{ phone }}</span>
  </span>
  <span v-else class="unassigned">待分配</span>
</template>

<style scoped>
.courier {
  display: inline-flex;
  flex-direction: row;
  align-items: baseline;
  gap: 6px;
  max-width: 100%;
  overflow: hidden;
  white-space: nowrap;
  text-overflow: ellipsis;
}

.phone {
  color: var(--color-text-tertiary);
  font-size: var(--font-caption-size);
}

.unassigned {
  color: var(--color-text-tertiary);
}
</style>
