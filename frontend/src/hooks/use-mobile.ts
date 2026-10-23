import * as React from "react"

const MOBILE_BREAKPOINT = 768
const MOBILE_QUERY = `(max-width: ${MOBILE_BREAKPOINT - 1}px)`

// One MediaQueryList shared by subscribe and getSnapshot — matchMedia
// allocates, and useSyncExternalStore reads the snapshot on every render.
const mql = window.matchMedia(MOBILE_QUERY)

function subscribe(onChange: () => void) {
  mql.addEventListener("change", onChange)
  return () => mql.removeEventListener("change", onChange)
}

function getSnapshot() {
  return mql.matches
}

// Rewritten from the shadcn sidebar-01 hook (useState + useEffect) to
// useSyncExternalStore, which the project's react-hooks lint rules allow.
export function useIsMobile() {
  return React.useSyncExternalStore(subscribe, getSnapshot, () => false)
}
