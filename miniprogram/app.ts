/// <reference path="./typings/index.d.ts" />

import { cleanupDevMockResidue } from './utils/devMock'
import { BUILD_BASE_URL } from './utils/buildConfig'

App<IAppOption>({
  globalData: {
    // 由 scripts/build-config.mjs 按构建环境（MP_BASE_URL / config/production.json）注入；生产恒为 HTTPS 真实域名。
    baseUrl: BUILD_BASE_URL,
    // 默认不减弱动效；设置页/系统能力变化后写入，页面根节点挂载 .reduce-motion。
    reduceMotion: false,
  },

  onLaunch() {
    // M0 骨架：不做过期登录态恢复、不做启动埋点，避免把未定稿的会话策略固化进来。
    // 会话策略见 ADR-003（缓存 + 每请求读 auth_version）。
    cleanupDevMockResidue(this.globalData.baseUrl)
  },
})
