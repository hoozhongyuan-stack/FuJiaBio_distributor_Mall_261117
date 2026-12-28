<script setup lang="ts">
import { RouterView } from 'vue-router'
</script>

<template>
  <div class="app-root" data-platform="admin">
    <RouterView />
  </div>
</template>

<style>
html,
body,
#app,
.app-root {
  height: 100%;
  margin: 0;
}

body {
  font-family: var(--font-family-base);
  color: var(--color-text-primary);
  background: var(--color-bg-page);
}
</style>
