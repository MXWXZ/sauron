/** CEL string literal (JSON escaping matches the CEL string syntax). */
export const literal = (value: string) => JSON.stringify(value)

/**
 * Exact model-match condition: `model == "id"` for a single model, otherwise
 * `model in [...]`.
 */
export function modelMatchExpression(models: string[]) {
  return models.length === 1
    ? `model == ${literal(models[0])}`
    : `model in [${models.map((model) => literal(model)).join(", ")}]`
}
