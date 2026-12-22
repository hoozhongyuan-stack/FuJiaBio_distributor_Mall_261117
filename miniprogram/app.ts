/// <reference path="./typings/index.d.ts" />

import { cleanupDevMockResidue } from './utils/devMock'

App<IAppOption>({
  globalData: {
    baseUrl: '',
  },

  onLaunch() {
    // M0 骨架：不做过期登录态恢复、不做启动埋点，避免把未定稿的会话策略固化进来。
    // 会话策略见 ADR-003（缓存 + 每请求读 auth_version）。
    cleanupDevMockResidue(this.globalData.baseUrl)
  },
})
