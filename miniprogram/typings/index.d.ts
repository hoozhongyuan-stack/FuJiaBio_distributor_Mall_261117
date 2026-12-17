/// <reference types="miniprogram-api-typings" />

interface IAppOption {
  globalData: {
    /** 接口基地址，构建时按环境注入，不在代码里写死域名。 */
    baseUrl: string
  }
}
