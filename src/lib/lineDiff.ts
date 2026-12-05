export type DiffLineKind = 'context' | 'add' | 'remove' | 'hunk'

export interface DiffLine {
  kind: DiffLineKind
  text: string
  oldLine?: number
  newLine?: number
}

export interface LineDiffResult {
  lines: DiffLine[]
  addedCount: number
  removedCount: number
  hasChanges: boolean
}

const MAX_LCS_CELLS = 360_000

/**
 * 轻量逐行 Diff：中短笔记使用精确 LCS 算法，超长文本退化为前后公共前缀/后缀比对，
 * 并自动折叠大段未变更上下文（每处改动保留前后 3 行上下文），便于审阅聚焦真实变更。
 */
export function computeLineDiff(beforeText: string, afterText: string, contextRadius = 3): LineDiffResult {
  const oldLines = beforeText === '' ? [] : beforeText.replace(/\r\n/g, '\n').split('\n')
  const newLines = afterText === '' ? [] : afterText.replace(/\r\n/g, '\n').split('\n')

  let raw: DiffLine[] = []

  // 先剥离公共前缀与公共后缀，大幅缩小 DP 规模
  let prefix = 0
  while (prefix < oldLines.length && prefix < newLines.length && oldLines[prefix] === newLines[prefix]) {
    prefix += 1
  }

  let oldEnd = oldLines.length
  let newEnd = newLines.length
  while (oldEnd > prefix && newEnd > prefix && oldLines[oldEnd - 1] === newLines[newEnd - 1]) {
    oldEnd -= 1
    newEnd -= 1
  }

  for (let i = 0; i < prefix; i += 1) {
    raw.push({ kind: 'context', text: oldLines[i], oldLine: i + 1, newLine: i + 1 })
  }

  const midOld = oldLines.slice(prefix, oldEnd)
  const midNew = newLines.slice(prefix, newEnd)

  if (midOld.length === 0 && midNew.length === 0) {
    // 完全一致
  } else if (midOld.length * midNew.length <= MAX_LCS_CELLS) {
    const m = midOld.length
    const n = midNew.length
    const dp = new Uint32Array((m + 1) * (n + 1))
    const stride = n + 1

    for (let i = m - 1; i >= 0; i -= 1) {
      const rowOffset = i * stride
      const nextRowOffset = (i + 1) * stride
      for (let j = n - 1; j >= 0; j -= 1) {
        if (midOld[i] === midNew[j]) {
          dp[rowOffset + j] = dp[nextRowOffset + j + 1] + 1
        } else {
          const down = dp[nextRowOffset + j]
          const right = dp[rowOffset + j + 1]
          dp[rowOffset + j] = down >= right ? down : right
        }
      }
    }

    let i = 0
    let j = 0
    while (i < m && j < n) {
      if (midOld[i] === midNew[j]) {
        raw.push({
          kind: 'context',
          text: midOld[i],
          oldLine: prefix + i + 1,
          newLine: prefix + j + 1,
        })
        i += 1
        j += 1
      } else if (dp[(i + 1) * stride + j] >= dp[i * stride + j + 1]) {
        raw.push({ kind: 'remove', text: midOld[i], oldLine: prefix + i + 1 })
        i += 1
      } else {
        raw.push({ kind: 'add', text: midNew[j], newLine: prefix + j + 1 })
        j += 1
      }
    }
    while (i < m) {
      raw.push({ kind: 'remove', text: midOld[i], oldLine: prefix + i + 1 })
      i += 1
    }
    while (j < n) {
      raw.push({ kind: 'add', text: midNew[j], newLine: prefix + j + 1 })
      j += 1
    }
  } else {
    for (let i = 0; i < midOld.length; i += 1) {
      raw.push({ kind: 'remove', text: midOld[i], oldLine: prefix + i + 1 })
    }
    for (let j = 0; j < midNew.length; j += 1) {
      raw.push({ kind: 'add', text: midNew[j], newLine: prefix + j + 1 })
    }
  }

  for (let i = oldEnd, j = newEnd; i < oldLines.length; i += 1, j += 1) {
    raw.push({ kind: 'context', text: oldLines[i], oldLine: i + 1, newLine: j + 1 })
  }

  let addedCount = 0
  let removedCount = 0
  const changedIndices: number[] = []
  for (let idx = 0; idx < raw.length; idx += 1) {
    if (raw[idx].kind === 'add') {
      addedCount += 1
      changedIndices.push(idx)
    } else if (raw[idx].kind === 'remove') {
      removedCount += 1
      changedIndices.push(idx)
    }
  }

  if (changedIndices.length === 0) {
    return { lines: [], addedCount: 0, removedCount: 0, hasChanges: false }
  }

  // 折叠远离变更区域的上下文行
  const keep = new Uint8Array(raw.length)
  for (const idx of changedIndices) {
    const start = Math.max(0, idx - contextRadius)
    const end = Math.min(raw.length - 1, idx + contextRadius)
    for (let k = start; k <= end; k += 1) {
      keep[k] = 1
    }
  }

  const collapsed: DiffLine[] = []
  let idx = 0
  while (idx < raw.length) {
    if (keep[idx]) {
      collapsed.push(raw[idx])
      idx += 1
    } else {
      let hidden = 0
      while (idx < raw.length && !keep[idx]) {
        hidden += 1
        idx += 1
      }
      if (hidden > 0) {
        collapsed.push({
          kind: 'hunk',
          text: `… 已折叠 ${hidden} 行未改动内容 …`,
        })
      }
    }
  }

  return {
    lines: collapsed,
    addedCount,
    removedCount,
    hasChanges: true,
  }
}
