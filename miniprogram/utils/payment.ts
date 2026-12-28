/**
 * 微信支付调起：把后端返回的 `prepay` 交给 `wx.requestPayment`。
 *
 * 只负责「拉起收银台」，不判定支付结果：回调是服务端入账的来源，
 * 前端在用户完成支付后只能提示「支付确认中」并回查订单状态，不能伪造成功。
 */

import { PrepayInfo } from './api'

/** 返回 true 表示用户在收银台完成了支付（最终是否入账仍以订单状态为准）。 */
export function invokeWechatPay(prepay: PrepayInfo): Promise<boolean> {
  return new Promise<boolean>((resolve) => {
    wx.requestPayment({
      timeStamp: prepay.timeStamp,
      nonceStr: prepay.nonceStr,
      package: prepay.package,
      paySign: prepay.paySign,
      // 后端透传微信的签名算法，契约里是字符串，这里按基础库的枚举收窄。
      signType: prepay.signType as WechatMiniprogram.RequestPaymentOption['signType'],
      success: () => resolve(true),
      fail: () => resolve(false),
    })
  })
}
