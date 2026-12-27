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

// R-1：未加引号的锚点/别名/合并键必须显式抛错（块/行内/flow 均覆盖）
for (const [label, source, pattern] of [
  ['块锚点', 'a: &anchor 1\n', /锚点\/别名\/合并键/],
  ['块别名', 'a: *alias\n', /锚点\/别名\/合并键/],
  ['块合并键', 'child:\n  <<: *base\n', /锚点\/别名\/合并键/],
  ['行内 flow 锚点', 'a: { b: &x 1, c: 2 }\n', /锚点\/别名\/合并键/],
  ['行内 flow 别名', 'a: [*alias]\n', /锚点\/别名\/合并键/],
  ['flow 合并键', 'a: { <<: *base, x: 1 }\n', /锚点\/别名\/合并键/],
]) {
  assert.throws(() => parseYaml(source), pattern, `${label}必须显式抛错`)
}

// 引号包裹的普通文本不算锚点/别名（例如 image/* 不误伤）
assert.deepEqual(parseYaml("a: '&kept'\nb: \"*kept\"\nc: image/*\n"), {
  a: '&kept',
  b: '*kept',
  c: 'image/*',
})

// R-1：映射键用自有属性写入，__proto__ 等键不丢且不污染原型
{
  const block = parseYaml('__proto__: 1\nsafe: 2\n')
  assert.equal(Object.prototype.hasOwnProperty.call(block, '__proto__'), true, '__proto__ 键不得丢失')
  assert.equal(block['__proto__'], 1)
  assert.equal(block.safe, 2)

  const nested = parseYaml('__proto__:\n  polluted: true\nsafe: 1\n')
  assert.equal(Object.prototype.hasOwnProperty.call(nested, '__proto__'), true)
  assert.equal(nested['__proto__'].polluted, true)
  assert.equal({}.polluted, undefined, '__proto__ 不得污染 Object.prototype')

  const flow = parseYaml('root: {__proto__: 3, x: 4}\n').root
  assert.equal(Object.prototype.hasOwnProperty.call(flow, '__proto__'), true)
  assert.equal(flow['__proto__'], 3)
  assert.equal(flow.x, 4)
}

console.log('yaml-mini 回归用例通过：超子集语法抛错、__proto__ 键保留且合法子集解析一致')
