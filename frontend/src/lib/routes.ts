/** Single source of route paths shared by the route table and `nav.ts`. */
export const routes = {
  login: "/",
  dashboard: "/dashboard",
  requestLogs: "/request-logs",
  virtualKeys: "/virtual-keys",
  upstreamLlms: "/upstream-llms",
  routerPolicies: "/router-policies",
  setting: "/setting",
} as const
