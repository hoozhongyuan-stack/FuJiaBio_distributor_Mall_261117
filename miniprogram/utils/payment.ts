/**
 * 微信支付调起与支付结果收敛。
 *
 * 只负责把后端返回的 `prepay` 交给 `wx.requestPayment`，以及回调后按契约收敛支付单：
 * - 先 `GET /payments/{payment_no}`，已到终态直接返回，不再打渠道查单；
 * - 非终态（含 `unknown` / `pending`）调 `POST /payments/{payment_no}/sync` 主动查单，
 *   下一轮 GET 同时承接渠道异步回调已入账的结果（无自动查单 worker）；
 * - 收银台回调（成功或失败/取消）都不作为入账事实，只有后端支付单终态才算数。
 */

import { fetchPayment, PaymentInfo, PrepayInfo, syncPayment } from './api'
import { describeError, isApiError, isSessionTerminated } from './request'

/** 返回 true 表示用户在收银台完成了支付动作（最终是否入账仍以支付单/订单状态为准）。 */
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

export type PaymentConvergenceState = 'succeeded' | 'failed' | 'confirming'

export interface PaymentConvergenceResult {
  /** `failed` 含支付单 `failed` / `closed`；`confirming` 表示仍在确认中（含本次查询失败但未判支付失败）。 */
  state: PaymentConvergenceState
  /** 最近一次从服务端拿到的支付单状态；查询全部失败时保留进入收敛前的状态或空串。 */
  status: string
  paymentNo: string
  message: string
  requestId: string
  /** 最后一轮查询/查单是否因接口或网络失败未拿到新状态（区别于支付单明确 `failed`）。 */
  queryFailed: boolean
  /** 是否适合用户继续手动点「重新确认」（401/403/404 等权限类错误不在自动循环里重试）。 */
  retryable: boolean
  sessionTerminated: boolean
}

export interface PaymentConvergenceOptions {
  /** 最大 GET→sync 轮数，默认 3；避免无限轮询打渠道。 */
  maxAttempts?: number
  /** 非终态轮次间隔毫秒，默认 1000。 */
  intervalMs?: number
  sleep?: (ms: number) => Promise<void>
  onUpdate?: (payment: PaymentInfo) => void
  /** 测试注入用；生产默认走 `utils/api.ts` 封装。 */
  getPayment?: (paymentNo: string) => Promise<PaymentInfo>
  postSync?: (paymentNo: string) => Promise<PaymentInfo>
}

const DEFAULT_MAX_ATTEMPTS = 3
const DEFAULT_INTERVAL_MS = 1000
/** 同一支付单在途收敛 Promise 合并：重复点击共享同一次查单，结束后释放供手动重试。 */
const inflightConvergences = new Map<string, Promise<PaymentConvergenceResult>>()

function isTerminalFailure(status: string): boolean {
  return status === 'failed' || status === 'closed'
}

function isSessionFailure(error: unknown): boolean {
  if (typeof isSessionTerminated === 'function' && isSessionTerminated(error)) return true
  return isApiError(error) && error.status === 401
}

/** 权限/资源类错误重复打接口不会收敛；瞬时网络、429、5xx 才在轮次间自动重试。 */
function isRetryableQueryError(error: unknown): boolean {
  if (!isApiError(error)) return true
  if (error.status === 0 || error.status === 429 || error.status >= 500) return true
  return false
}

function terminalResult(payment: PaymentInfo): PaymentConvergenceResult | null {
  if (payment.status === 'succeeded') {
    return {
      state: 'succeeded',
      status: payment.status,
      paymentNo: payment.payment_no,
      message: '支付成功',
      requestId: '',
      queryFailed: false,
      retryable: false,
      sessionTerminated: false,
    }
  }
  if (isTerminalFailure(payment.status)) {
    return {
      state: 'failed',
      status: payment.status,
      paymentNo: payment.payment_no,
      message: payment.status === 'closed' ? '支付单已关闭，请查看订单最新状态' : '支付失败，可重新发起支付',
      requestId: '',
      queryFailed: false,
      retryable: false,
      sessionTerminated: false,
    }
  }
  return null
}

function defaultSleep(ms: number): Promise<void> {
  if (ms <= 0) return Promise.resolve()
  return new Promise((resolve) => {
    setTimeout(resolve, ms)
  })
}

function nonRetryableQueryResult(
  paymentNo: string,
  status: string,
  error: unknown,
  sessionTerminated: boolean,
): PaymentConvergenceResult {
  const view = describeError(error)
  const reason = view.message !== '' ? view.message : '暂时无法查询支付结果'
  return {
    state: 'confirming',
    status,
    paymentNo,
    message: sessionTerminated
      ? '登录状态已失效，请重新登录后核实支付结果，切勿重复支付'
      : `支付结果尚未确认（${reason}），请勿重复支付`,
    requestId: view.request_id,
    queryFailed: true,
    retryable: false,
    sessionTerminated,
  }
}

async function runConvergence(
  paymentNo: string,
  options: PaymentConvergenceOptions,
): Promise<PaymentConvergenceResult> {
  const maxAttemptsRaw = options.maxAttempts === undefined ? DEFAULT_MAX_ATTEMPTS : options.maxAttempts
  const maxAttempts = Number.isFinite(maxAttemptsRaw)
    ? Math.min(5, Math.max(1, Math.floor(maxAttemptsRaw)))
    : DEFAULT_MAX_ATTEMPTS
  const intervalMs = options.intervalMs === undefined ? DEFAULT_INTERVAL_MS : Math.max(0, options.intervalMs)
  const sleep = options.sleep === undefined ? defaultSleep : options.sleep
  const getPayment = options.getPayment === undefined ? fetchPayment : options.getPayment
  const postSync = options.postSync === undefined ? syncPayment : options.postSync

  let lastPayment: PaymentInfo | null = null
  let lastError: unknown = null

  const notify = (payment: PaymentInfo) => {
    if (options.onUpdate !== undefined) options.onUpdate(payment)
  }

  for (let attempt = 1; attempt <= maxAttempts; attempt += 1) {
    lastError = null
    let fetched: PaymentInfo | null = null
    try {
      fetched = await getPayment(paymentNo)
    } catch (error) {
      if (isSessionFailure(error)) {
        return nonRetryableQueryResult(paymentNo, lastPayment === null ? '' : lastPayment.status, error, true)
      }
      if (!isRetryableQueryError(error)) {
        return nonRetryableQueryResult(paymentNo, lastPayment === null ? '' : lastPayment.status, error, false)
      }
      lastError = error
    }
    if (fetched !== null) {
      lastPayment = fetched
      notify(fetched)
      const done = terminalResult(fetched)
      if (done !== null) return done
    }

    // GET 非终态或 GET 瞬时失败时，都尝试一次 `/sync`：它既查渠道也把明确成功落账。
    let synced: PaymentInfo | null = null
    try {
      synced = await postSync(paymentNo)
      lastError = null
    } catch (error) {
      if (isSessionFailure(error)) {
        return nonRetryableQueryResult(paymentNo, lastPayment === null ? '' : lastPayment.status, error, true)
      }
      if (!isRetryableQueryError(error)) {
        return nonRetryableQueryResult(paymentNo, lastPayment === null ? '' : lastPayment.status, error, false)
      }
      lastError = error
    }
    if (synced !== null) {
      lastPayment = synced
      notify(synced)
      const done = terminalResult(synced)
      if (done !== null) return done
    }

    if (attempt < maxAttempts) await sleep(intervalMs)
  }

  const status = lastPayment === null ? '' : lastPayment.status
  const queryFailed = lastError !== null
  const view = lastError === null ? null : describeError(lastError)
  let message = '支付仍在确认中，可点击「重新确认」刷新结果'
  if (queryFailed) {
    message = '支付仍在确认中（本次查询未成功），请点击「重新确认」重试，请勿重复支付'
  } else if (status === 'unknown') {
    message = '支付结果仍在确认中，请勿重复支付；可点击「重新确认」继续查单'
  }

  return {
    state: 'confirming',
    status,
    paymentNo,
    message,
    requestId: view === null ? '' : view.request_id,
    queryFailed,
    retryable: true,
    sessionTerminated: false,
  }
}

/**
 * 将支付单收敛到「成功 / 失败 / 仍在确认中」。同一 `payment_no` 并发调用共享同一次在途收敛，
 * 防止重复点击同时触发多次渠道查单；Promise 结束后清除占位，用户手动重试可再次发起。
 */
export function convergePayment(
  paymentNo: string,
  options: PaymentConvergenceOptions = {},
): Promise<PaymentConvergenceResult> {
  const key = paymentNo.trim()
  if (key === '') {
    return Promise.resolve({
      state: 'confirming',
      status: '',
      paymentNo: '',
      message: '支付单号缺失，无法自动确认结果；请刷新订单查看，切勿重复支付',
      requestId: '',
      queryFailed: true,
      retryable: false,
      sessionTerminated: false,
    })
  }
  const existing = inflightConvergences.get(key)
  if (existing !== undefined) return existing
  const task = runConvergence(key, options)
  inflightConvergences.set(key, task)
  const cleanup = () => {
    if (inflightConvergences.get(key) === task) inflightConvergences.delete(key)
  }
  void task.then(cleanup, cleanup)
  return task
}
