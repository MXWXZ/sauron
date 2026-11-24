/**
 * Single source of truth for route paths — consumed by the route table,
 * `nav.ts`, navigation calls, and redirects, so a route rename is one edit.
 */
export const routes = {
  login: "/",
  dashboard: "/dashboard",
  requestLogs: "/request-logs",
  virtualKeys: "/virtual-keys",
  upstreamLlms: "/upstream-llms",
  routerPolicies: "/router-policies",
  setting: "/setting",
} as const
