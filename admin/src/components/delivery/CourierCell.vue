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
  flex-direction: column;
}

.phone {
  color: #8a919f;
  font-size: 12px;
}

.unassigned {
  color: #8a919f;
}
</style>
