/// <reference types="miniprogram-api-typings" />

interface IAppOption {
  globalData: {
    /** 接口基地址，构建时按环境注入，不在代码里写死域名。 */
    baseUrl: string
    /** 「减少动效」全局开关：骨架在根节点挂载 .reduce-motion 后静止在 opacity 1。 */
    reduceMotion: boolean
  }
}
