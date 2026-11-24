import { lazy } from "react"

/**
 * CodeMirror is heavy; this is the single lazy entry point for the JSON
 * editor, shared by the model-schema dialog and the request-log body viewer.
 */
export const LazyJsonEditor = lazy(() =>
  import("./json-editor.tsx").then((module) => ({
    default: module.JsonEditor,
  }))
)
