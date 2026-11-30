import { MAX_BATCH_SIZE } from "./api.ts"

/** One editable upstream row of a batch create. */
export type BatchCreateItem = {
  /** Stable React key; never sent to the API. */
  id: string
  name: string
  apiKey: string
}

let nextId = 0
// A per-module prefix keeps row ids unique across Fast Refresh re-evaluations.
const idPrefix = Math.random().toString(36).slice(2)

/** Create a batch row with a stable id. */
export function newBatchCreateItem(name = "", apiKey = ""): BatchCreateItem {
  nextId += 1
  return { id: `${idPrefix}-${nextId}`, name, apiKey }
}

/** Whether every row names a distinct, non-empty upstream. */
export function batchCreateItemsValid(items: readonly BatchCreateItem[]) {
  if (items.length === 0 || items.length > MAX_BATCH_SIZE) {
    return false
  }
  const names = new Set<string>()
  return items.every(({ name }) => {
    if (name === "" || names.has(name)) {
      return false
    }
    names.add(name)
    return true
  })
}
