// 最小 YAML 子集解析器（无第三方依赖），只服务于 contracts/check.mjs 对 openapi.yaml 的
// 结构校验：支持缩进映射/序列、行内 flow 映射/序列、引号字符串、块标量（| / >）。
// 不支持锚点/别名/多文档等 OpenAPI 契约未使用的语法；遇到超出子集的写法会直接抛错，
// 以便 CI 立刻发现契约里出现了校验器无法理解的格式。

// 仅支持本文件头声明的 YAML 子集；锚点(&)、别名(*)、合并键(<<)、标签(!)等
// 未加引号的超子集语法必须显式抛错，避免解析器静默产出错误结构或丢失对象引用语义。
function assertPlainTextSupported(text, context) {
  // 仅在 token 边界识别锚点/别名/合并键（如 `&a`、`*a`、`<<` 或 `<<: *base`），
  // 不误伤普通文本中的 `image/*`、`a&b` 等子串。
  if (
    /(^|[\s,\[\]{}])[&*][A-Za-z0-9_-]*/.test(text) ||
    /(^|[\s,\[\]{}])<<(?=$|[\s,\[\]{}:])/.test(text)
  ) {
    throw new Error(`不支持的 YAML 超子集语法（锚点/别名/合并键）${context}: ${text}`)
  }
  if (/(^|[\s,\[\]{}])![A-Za-z0-9_!\-]+/.test(text)) {
    throw new Error(`不支持的 YAML 超子集语法（标签）${context}: ${text}`)
  }
}

function isQuotedText(text) {
  const t = text.trim()
  return t.length >= 2 && ((t[0] === "'" && t.endsWith("'")) || (t[0] === '"' && t.endsWith('"')))
}

/** 使用自有属性写入映射键，确保 `__proto__` 等键不丢且不污染 Object.prototype。 */
function setOwnEntry(target, key, value) {
  Object.defineProperty(target, key, {
    value,
    enumerable: true,
    writable: true,
    configurable: true,
  })
}

function indentOf(line) {
  let i = 0
  while (i < line.length && line[i] === ' ') i++
  return i
}

function splitKey(text) {
  let quote = null
  let depth = 0
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]
    if (quote) {
      if (ch === quote) quote = null
      continue
    }
    if (ch === "'" || ch === '"') {
      quote = ch
      continue
    }
    if (ch === '{' || ch === '[') depth++
    if (ch === '}' || ch === ']') depth--
    if (ch === ':' && depth === 0) {
      const next = text[i + 1]
      if (next === undefined || next === ' ' || next === '\t') {
        return [text.slice(0, i).trim(), text.slice(i + 1).trim()]
      }
    }
  }
  return null
}

function unquote(text) {
  const t = text.trim()
  if (t.length >= 2 && ((t[0] === "'" && t.endsWith("'")) || (t[0] === '"' && t.endsWith('"')))) {
    const inner = t.slice(1, -1)
    return t[0] === "'" ? inner.replace(/''/g, "'") : inner.replace(/\\"/g, '"').replace(/\\\\/g, '\\')
  }
  return t
}

function flowBalance(text) {
  let quote = null
  let balance = 0
  for (let i = 0; i < text.length; i++) {
    const ch = text[i]
    if (quote) {
      if (ch === quote) quote = null
      continue
    }
    if (ch === "'" || ch === '"') {
      quote = ch
      continue
    }
    if (ch === '[' || ch === '{') balance++
    if (ch === ']' || ch === '}') balance--
  }
  return balance
}

function parseFlowScalar(text) {
  const t = text.trim()
  if (t === 'true') return true
  if (t === 'false') return false
  if (t === 'null' || t === '~' || t === '') return null
  if (t[0] === "'" || t[0] === '"') return unquote(t)
  assertPlainTextSupported(t, 'flow scalar')
  if (/^-?\d+$/.test(t)) return Number(t)
  return t
}

function parseFlow(text, start = 0) {
  let i = start
  const n = text.length
  const skip = () => {
    while (i < n && (text[i] === ' ' || text[i] === '\t')) i++
  }

  function parseQuoted() {
    const q = text[i]
    i++
    let out = ''
    while (i < n) {
      const ch = text[i]
      if (ch === q) {
        if (q === "'" && text[i + 1] === "'") {
          out += "'"
          i += 2
          continue
        }
        i++
        return out
      }
      if (q === '"' && ch === '\\' && i + 1 < n) {
        out += text[i + 1]
        i += 2
        continue
      }
      out += ch
      i++
    }
    throw new Error('flow 字符串未闭合')
  }

  function parseValue() {
    skip()
    const ch = text[i]
    if (ch === '{') return parseMap()
    if (ch === '[') return parseSeq()
    if (ch === "'" || ch === '"') return parseQuoted()
    const from = i
    let depth = 0
    while (i < n) {
      const c = text[i]
      if (c === '{' || c === '[') depth++
      else if (c === '}' || c === ']') {
        if (depth === 0) break
        depth--
      } else if (c === ',' && depth === 0) break
      i++
    }
    return parseFlowScalar(text.slice(from, i))
  }

  function parseMap() {
    const out = {}
    i++ // {
    skip()
    if (text[i] === '}') {
      i++
      return out
    }
    while (i < n) {
      skip()
      if (text[i] === '}') {
        i++
        return out
      }
      let key
      if (text[i] === "'" || text[i] === '"') {
        key = parseQuoted()
      } else {
        const from = i
        while (i < n && text[i] !== ':') i++
        key = text.slice(from, i).trim()
        assertPlainTextSupported(key, 'flow map key')
      }
      skip()
      if (text[i] !== ':') throw new Error('flow 映射缺少冒号')
      i++
      skip()
      setOwnEntry(out, key, parseValue())
      skip()
      if (text[i] === ',') {
        i++
        continue
      }
      if (text[i] === '}') {
        i++
        return out
      }
      throw new Error(`flow 映射分隔异常 at ${i}: ${text.slice(Math.max(0, i - 10), i + 10)}`)
    }
    throw new Error('flow 映射未闭合')
  }

  function parseSeq() {
    const out = []
    i++ // [
    skip()
    if (text[i] === ']') {
      i++
      return out
    }
    while (i < n) {
      out.push(parseValue())
      skip()
      if (text[i] === ',') {
        i++
        continue
      }
      if (text[i] === ']') {
        i++
        return out
      }
      throw new Error(`flow 序列分隔异常 at ${i}`)
    }
    throw new Error('flow 序列未闭合')
  }

  const value = parseValue()
  return { value, end: i }
}

export function parseYaml(text) {
  const lines = text.replace(/\r\n/g, '\n').split('\n')

  const isIgnorable = (line) => {
    const t = line.trim()
    return t === '' || t.startsWith('#') || t === '---'
  }
  const nextMeaningful = (idx) => {
    while (idx < lines.length && isIgnorable(lines[idx])) idx++
    return idx
  }

  function parseBlock(idx, indent) {
    const line = lines[idx]
    const trimmed = line.trim()
    if (trimmed === '-' || trimmed.startsWith('- ')) return parseSeq(idx, indent)
    return parseMap(idx, indent)
  }

  function parseBlockScalar(idx, parentIndent) {
    const out = []
    let base = null
    while (idx < lines.length) {
      const line = lines[idx]
      if (line.trim() === '') {
        out.push('')
        idx++
        continue
      }
      const ind = indentOf(line)
      if (ind <= parentIndent) break
      if (base === null) base = ind
      out.push(line.slice(Math.min(base, ind)))
      idx++
    }
    return [out.join('\n').trimEnd(), idx]
  }

  function parseValueText(rest) {
    const t = rest.trim()
    if (t.startsWith('{') || t.startsWith('[')) {
      const { value, end } = parseFlow(t, 0)
      if (t.slice(end).trim() !== '') {
        throw new Error(`flow 值后有多余内容: ${t}`)
      }
      return value
    }
    return parseFlowScalar(t)
  }

  function parseMap(idx, indent) {
    const out = {}
    while (true) {
      idx = nextMeaningful(idx)
      if (idx >= lines.length) break
      const line = lines[idx]
      const ind = indentOf(line)
      if (ind < indent) break
      if (ind > indent) throw new Error(`缩进异常 line ${idx + 1}: ${line}`)
      const trimmed = line.trim()
      if (trimmed === '-' || trimmed.startsWith('- ')) break
      const split = splitKey(trimmed)
      if (!split) {
        throw new Error(`不是合法的键值行（超出 YAML 子集或等缩进多行纯量）line ${idx + 1}: ${line}`)
      }
      const [keyRaw, rest] = split
      if (!isQuotedText(keyRaw)) assertPlainTextSupported(keyRaw, `line ${idx + 1} key`)
      const key = unquote(keyRaw)
      idx++
      if (rest === '|' || rest === '|-' || rest === '>' || rest === '>-') {
        const [value, next] = parseBlockScalar(idx, indent)
        setOwnEntry(out, key, value)
        idx = next
      } else if (rest === '') {
        const next = nextMeaningful(idx)
        if (next >= lines.length || indentOf(lines[next]) <= indent) {
          setOwnEntry(out, key, null)
        } else {
          const childIndent = indentOf(lines[next])
          const [value, nextIdx] = parseBlock(next, childIndent)
          setOwnEntry(out, key, value)
          idx = nextIdx
        }
      } else {
        let full = rest
        let balance = flowBalance(full)
        while (balance > 0 && idx < lines.length) {
          const cont = lines[idx].trim()
          if (cont === '' || cont.startsWith('#')) {
            idx++
            continue
          }
          full += ' ' + cont
          balance = flowBalance(full)
          idx++
        }
        setOwnEntry(out, key, parseValueText(full))
      }
    }
    return [out, idx]
  }

  function parseSeq(idx, indent) {
    const out = []
    while (true) {
      idx = nextMeaningful(idx)
      if (idx >= lines.length) break
      const line = lines[idx]
      const ind = indentOf(line)
      if (ind < indent) break
      if (ind > indent) throw new Error(`序列缩进异常 line ${idx + 1}: ${line}`)
      const trimmed = line.trim()
      if (!(trimmed === '-' || trimmed.startsWith('- '))) break
      const content = trimmed === '-' ? '' : trimmed.slice(1).trimStart()
      if (content === '') {
        const next = nextMeaningful(idx + 1)
        if (next >= lines.length || indentOf(lines[next]) <= indent) {
          out.push(null)
          idx = next
        } else {
          const [value, nextIdx] = parseBlock(next, indentOf(lines[next]))
          out.push(value)
          idx = nextIdx
        }
        continue
      }
      if (content.startsWith('{') || content.startsWith('[')) {
        out.push(parseValueText(content))
        idx++
        continue
      }
      // `- key: value`：把当前行改写成与后续行同缩进的映射行，再交给 parseMap
      const split = splitKey(content)
      if (split) {
        const itemIndent = indent + 2
        lines[idx] = ' '.repeat(itemIndent) + content
        const [value, nextIdx] = parseMap(idx, itemIndent)
        out.push(value)
        idx = nextIdx
        continue
      }
      out.push(parseFlowScalar(content))
      idx++
    }
    return [out, idx]
  }

  const start = nextMeaningful(0)
  if (start >= lines.length) return {}
  const [doc, end] = parseBlock(start, indentOf(lines[start]))
  const trailing = nextMeaningful(end)
  if (trailing < lines.length) {
    throw new Error(`YAML 解析后仍有余留内容 line ${trailing + 1}: ${lines[trailing]}`)
  }
  return doc
}
