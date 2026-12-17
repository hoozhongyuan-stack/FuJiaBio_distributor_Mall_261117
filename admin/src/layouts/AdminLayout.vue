<script setup lang="ts">
import { RouterView } from 'vue-router'

// 空布局：只有侧边占位与头部，业务导航随模块里程碑补入。
</script>

<template>
  <el-container class="layout">
    <el-aside width="200px" class="aside">
      <div class="brand">订货后台</div>
      <div class="nav-placeholder">导航待接入</div>
    </el-aside>

    <el-container>
      <el-header class="header">
        <span>M0 骨架</span>
      </el-header>
      <el-main>
        <RouterView />
      </el-main>
    </el-container>
  </el-container>
</template>

<style scoped>
.layout {
  height: 100%;
}

.aside {
  background: #1f2937;
  color: #fff;
  padding: 16px;
}

.brand {
  font-size: 16px;
  font-weight: 600;
  margin-bottom: 24px;
}

.nav-placeholder {
  color: #9aa4b2;
  font-size: 12px;
}

.header {
  display: flex;
  align-items: center;
  background: #fff;
  border-bottom: 1px solid #e5e7eb;
  font-size: 13px;
  color: #6b7280;
}
</style>
