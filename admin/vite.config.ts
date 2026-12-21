import { fileURLToPath, URL } from 'node:url'
import { defineConfig } from 'vitest/config'
import vue from '@vitejs/plugin-vue'

export default defineConfig({
  plugins: [vue()],
  resolve: {
    alias: {
      '@': fileURLToPath(new URL('./src', import.meta.url)),
    },
  },
  server: {
    port: 5173,
    proxy: {
      // 本地开发直连后端；生产由 Nginx 反向代理，前端不感知。
      // 基路径与契约 servers、后端路由、Nginx 一致：/api/v1
      '/api/v1': {
        target: 'http://127.0.0.1:8080',
        changeOrigin: true,
      },
    },
  },
  test: {
    // 组件测试要真实挂载 `.vue`（@vue/test-utils），需要 DOM 环境。
    environment: 'happy-dom',
    setupFiles: ['./src/test/setup.ts'],
  },
})
