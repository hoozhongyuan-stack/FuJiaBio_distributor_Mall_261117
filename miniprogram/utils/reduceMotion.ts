/**
 * 「减少动效」全局开关。
 *
 * 规范要求：WXSS 媒体查询 + app.globalData.reduceMotion 双保险；
 * 设置入口写入 globalData 后，页面根节点按本方法读取并挂载 `.reduce-motion`。
 */
export function getReduceMotion(): boolean {
  const app = getApp<IAppOption>()
  return app !== undefined && app.globalData !== undefined && app.globalData.reduceMotion === true
}

/** 供设置页/调试写入开关；不触碰其他会话或业务状态。 */
export function setReduceMotion(enabled: boolean): void {
  const app = getApp<IAppOption>()
  if (app !== undefined && app.globalData !== undefined) {
    app.globalData.reduceMotion = enabled
  }
}
