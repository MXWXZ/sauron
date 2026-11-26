/** Single source of route paths shared by the route table and `nav.ts`. */
export const routes = {
  login: "/",
  dashboard: "/dashboard",
  requestLogs: "/request-logs",
  mcpLogs: "/mcp-logs",
  virtualKeys: "/virtual-keys",
  upstreamLlms: "/upstream-llms",
  routerPolicies: "/router-policies",
  upstreamMcps: "/upstream-mcps",
  setting: "/setting",
} as const
