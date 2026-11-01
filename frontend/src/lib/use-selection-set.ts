import { useCallback, useState } from "react"

/**
 * Draft selection for a checkbox list: seeds from `initial` and reports
 * whether all (or some) of the given `items` are selected. `clear` drops the
 * whole selection, e.g. when the list query changes.
 */
export function useSelectionSet(items: string[], initial: string[]) {
  const [selected, setSelected] = useState<Set<string>>(() => new Set(initial))
  const allSelected =
    items.length > 0 && items.every((item) => selected.has(item))
  const someSelected = !allSelected && items.some((item) => selected.has(item))

  const setSelection = useCallback((ids: string[], checked: boolean) => {
    setSelected((prev) => {
      const next = new Set(prev)
      for (const id of ids) {
        if (checked) {
          next.add(id)
        } else {
          next.delete(id)
        }
      }
      return next
    })
  }, [])

  const clear = useCallback(() => {
    setSelected(new Set())
  }, [])

  return { selected, allSelected, someSelected, setSelection, clear }
}
