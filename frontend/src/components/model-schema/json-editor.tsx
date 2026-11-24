import { json } from "@codemirror/lang-json"
import { HighlightStyle, syntaxHighlighting } from "@codemirror/language"
import { EditorView } from "@codemirror/view"
import { tags } from "@lezer/highlight"
import CodeMirror from "@uiw/react-codemirror"
import { useCallback, useEffect, useMemo, useRef } from "react"

import { InputGroup } from "@/components/ui/input-group"

/** Editor chrome; colors come from the app's light/dark CSS variables. */
const editorTheme = EditorView.theme({
  "&": {
    backgroundColor: "transparent",
    color: "var(--foreground)",
    fontSize: "0.75rem",
  },
  "&.cm-focused": { outline: "none !important" },
  ".cm-scroller": {
    fontFamily: "var(--font-mono, ui-monospace, monospace)",
    lineHeight: "1.625",
  },
  ".cm-content": {
    padding: "8px 10px",
    // Base themes hard-code a black/white caret for light/dark; follow the
    // app's dynamic tokens instead.
    caretColor: "var(--foreground) !important",
  },
  ".cm-line": { padding: "0" },
  ".cm-gutters": {
    backgroundColor: "transparent",
    color: "var(--muted-foreground)",
    border: "none",
  },
  ".cm-activeLine, .cm-activeLineGutter": { backgroundColor: "transparent" },
  ".cm-selectionBackground, &.cm-focused .cm-selectionBackground, .cm-content ::selection":
    {
      backgroundColor:
        "color-mix(in oklab, var(--primary) 20%, transparent) !important",
    },
  ".cm-cursor, .cm-dropCursor": {
    borderLeftColor: "var(--foreground) !important",
  },
})

/** JSON token colors, driven by `--syntax-*` in index.css. */
const jsonHighlightStyle = HighlightStyle.define([
  { tag: tags.propertyName, color: "var(--syntax-key)" },
  { tag: tags.string, color: "var(--syntax-string)" },
  { tag: tags.number, color: "var(--syntax-number)" },
  { tag: [tags.bool, tags.null], color: "var(--syntax-literal)" },
  {
    tag: [tags.punctuation, tags.separator, tags.brace, tags.squareBracket],
    color: "var(--muted-foreground)",
  },
])

/** Minimal chrome; the dialog does not need gutters, folds or search. */
const BASIC_SETUP = {
  lineNumbers: false,
  foldGutter: false,
  highlightActiveLine: false,
  highlightActiveLineGutter: false,
  highlightSelectionMatches: false,
  autocompletion: false,
  rectangularSelection: false,
  crosshairCursor: false,
  searchKeymap: false,
  foldKeymap: false,
  completionKeymap: false,
  lintKeymap: false,
  tabSize: 2,
}

/**
 * JSON editor with CodeMirror 6 and JSON syntax highlighting. Keeps the
 * controlled `value`/`onChange` contract of the dialog; styling follows the
 * app's light/dark tokens. Set `readOnly` to reuse it as a highlighted viewer
 * and `wrap` to soft-wrap long lines.
 */
export function JsonEditor({
  ariaLabel,
  value,
  onChange,
  invalid,
  readOnly = false,
  wrap = false,
}: {
  ariaLabel: string
  value: string
  onChange: (value: string) => void
  invalid: boolean
  readOnly?: boolean
  wrap?: boolean
}) {
  const extensions = useMemo(
    () => [
      json(),
      syntaxHighlighting(jsonHighlightStyle),
      EditorView.editable.of(!readOnly),
      ...(wrap ? [EditorView.lineWrapping] : []),
      EditorView.contentAttributes.of({
        "aria-label": ariaLabel,
        "aria-readonly": readOnly ? "true" : "false",
        "data-slot": "input-group-control",
        "aria-invalid": invalid ? "true" : "false",
      }),
    ],
    [ariaLabel, invalid, readOnly, wrap]
  )

  // The wrapper rebuilds its extensions when `onChange` changes identity, so
  // keep a stable callback and read the latest prop from a ref instead.
  const onChangeRef = useRef(onChange)
  useEffect(() => {
    onChangeRef.current = onChange
  }, [onChange])
  const handleChange = useCallback((next: string) => {
    onChangeRef.current(next)
  }, [])

  return (
    <InputGroup className="h-auto overflow-hidden">
      <CodeMirror
        className="w-full"
        value={value}
        onChange={handleChange}
        extensions={extensions}
        theme={editorTheme}
        basicSetup={BASIC_SETUP}
        indentWithTab={false}
        height="320px"
      />
    </InputGroup>
  )
}
