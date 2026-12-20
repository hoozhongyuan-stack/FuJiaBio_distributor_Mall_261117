// yaml-mini 回归用例（无第三方依赖）：确认超出子集的写法会抛错，不静默产出假结构。
import assert from 'node:assert/strict'
import { parseYaml } from './yaml-mini.mjs'

// P2-4：等缩进多行纯量必须抛错，而不是生成假键 {"第二行": null}
assert.throws(
  () => parseYaml('a:\n  description: 第一行\n  第二行\n'),
  /不是合法的键值行/,
  '等缩进多行纯量必须抛错（不能静默生成假键）',
)

// 顶层裸文本同样必须抛错
assert.throws(() => parseYaml('a: 1\nb\n'), /不是合法的键值行/)

// 合法子集：缩进映射、序列、多行 flow、块标量
assert.deepEqual(
  parseYaml('a:\n  b: 1\n  c:\n    - x: y\n      z: 2\n    - k\n'),
  { a: { b: 1, c: [{ x: 'y', z: 2 }, 'k'] } },
)

assert.deepEqual(
  parseYaml('enum: [a, b,\n  c]\nrequired: [x, y]\n'),
  { enum: ['a', 'b', 'c'], required: ['x', 'y'] },
)

assert.deepEqual(
  parseYaml('desc: |\n  第一行\n  第二行\nnext: 1\n'),
  { desc: '第一行\n第二行', next: 1 },
)

console.log('yaml-mini 回归用例通过：等缩进多行纯量抛错，合法子集解析一致')
