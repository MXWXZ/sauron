/** One model schema: the model id plus every other schema field. */
export type ModelSchema = {
  id: string
  [key: string]: unknown
}

/** Model schemas keyed by model id. */
export type ModelSchemas = Record<string, ModelSchema>
