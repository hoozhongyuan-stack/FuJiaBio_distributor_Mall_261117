/**
 * 行为断言：快速切 Tab 时旧请求响应被忽略，最新请求落地后骨架必须退出。
 *
 * 用 TypeScript 编译器把 `utils/requestGuard.ts` 转成 CommonJS 后直接执行，
 * 不引入额外测试依赖（node --test）。
 */

import assert from 'node:assert/strict'
import { readFileSync } from 'node:fs'
import { createRequire } from 'node:module'
import test from 'node:test'
import ts from 'typescript'

const source = readFileSync(new URL('../utils/requestGuard.ts', import.meta.url), 'utf8')
const { outputText } = ts.transpileModule(source, {
  compilerOptions: {
    module: ts.ModuleKind.CommonJS,
    target: ts.ScriptTarget.ES2020,
  },
})
const module = { exports: {} }
new Function('exports', 'require', 'module', outputText)(
  module.exports,
  createRequire(import.meta.url),
  module,
)
const { beginRequest, settleFailure, settleSuccess } = module.exports

test('快速切 Tab：旧响应被忽略，最新请求落地后骨架退出', () => {
  const first = beginRequest(0)
  assert.deepEqual(first, { seq: 1, loading: true })

  // 第一次请求尚未返回就切到第二个 Tab
  const second = beginRequest(first.seq)
  assert.deepEqual(second, { seq: 2, loading: true })

  // 旧请求返回（成功/失败）都被序号守卫忽略，骨架仍由最新请求持有
  assert.equal(settleSuccess(first.seq, second.seq), null)
  assert.equal(settleFailure(first.seq, second.seq), null)

  // 最新请求成功：退出骨架并落地
  assert.deepEqual(settleSuccess(second.seq, second.seq), { loading: false, loaded: true })

  // 最新请求失败：退出骨架且 loaded=false（不显示空态）
  assert.deepEqual(settleFailure(second.seq, second.seq), { loading: false, loaded: false })
})
