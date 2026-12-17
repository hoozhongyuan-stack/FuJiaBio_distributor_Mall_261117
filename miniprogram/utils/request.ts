/**
 * 请求层（M0 骨架：留空实现）。
 *
 * 契约来源：`contracts/openapi.yaml`。接入时需补齐：
 * 1. 基地址注入（`app.globalData.baseUrl`）；
 * 2. `miniBearer` 令牌注入；
 * 3. 代客下单时附加 `X-Acting-Customer-Id`（C01、§4.3）；
 * 4. 金额一律按 `bigint` 分处理，禁止浮点；
 * 5. 统一错误分支：401/403 跳登录，409 `STATE_CONFLICT` 用 `details.current_status`
 *    与 `details.allowed_actions` 刷新界面，不自行猜测状态。
 */

export interface RequestOptions {
  path: string
  method?: 'GET' | 'POST' | 'PUT' | 'DELETE'
  data?: Record<string, unknown>
  /** 写操作必须带幂等键（提交订单、支付、退款等）。 */
  idempotencyKey?: string
}

/** 业务错误体，字段与后端 `ApiError` 一致。 */
export interface ApiErrorBody {
  code: string
  message: string
  details?: Record<string, unknown>
}

export function request<T>(options: RequestOptions): Promise<T> {
  // 骨架阶段不发起真实请求，也不返回伪造数据，避免调用方误以为接口已通。
  return Promise.reject(
    new Error(`request layer not implemented (M0 skeleton): ${options.method ?? 'GET'} ${options.path}`),
  )
}

export function get<T>(path: string, data?: Record<string, unknown>): Promise<T> {
  return request<T>({ path, method: 'GET', data })
}

export function post<T>(
  path: string,
  data?: Record<string, unknown>,
  idempotencyKey?: string,
): Promise<T> {
  return request<T>({ path, method: 'POST', data, idempotencyKey })
}
