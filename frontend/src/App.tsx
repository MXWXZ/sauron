import { Navigate, Route, Routes } from "react-router"

import { Toaster } from "@/components/ui/toast"
import { AppLayout } from "@/layouts/app-layout.tsx"
import { isAuthenticated } from "@/lib/api.ts"
import { routes } from "@/lib/routes"
import { DashboardPage } from "@/pages/dashboard/index.tsx"
import { LoginPage } from "@/pages/login/index.tsx"
import { McpLogsPage } from "@/pages/mcp-logs/index.tsx"
import { NotFoundPage } from "@/pages/not-found/index.tsx"
import { RequestLogsPage } from "@/pages/request-logs/index.tsx"
import { RouterPoliciesPage } from "@/pages/router-policy/index.tsx"
import { SettingsPage } from "@/pages/settings/index.tsx"
import { UpstreamLlmsPage } from "@/pages/upstream-llm/index.tsx"
import { UpstreamMcpsPage } from "@/pages/upstream-mcp/index.tsx"
import { VirtualKeysPage } from "@/pages/virtual-keys/index.tsx"

export function App() {
  const authed = isAuthenticated()

  return (
    <>
      <Routes>
        <Route
          path={routes.login}
          element={
            authed ? <Navigate to={routes.dashboard} replace /> : <LoginPage />
          }
        />
        <Route element={<AppLayout />}>
          <Route path={routes.dashboard} element={<DashboardPage />} />
          <Route path={routes.requestLogs} element={<RequestLogsPage />} />
          <Route path={routes.mcpLogs} element={<McpLogsPage />} />
          <Route path={routes.virtualKeys} element={<VirtualKeysPage />} />
          <Route path={routes.upstreamLlms} element={<UpstreamLlmsPage />} />
          <Route
            path={routes.routerPolicies}
            element={<RouterPoliciesPage />}
          />
          <Route path={routes.upstreamMcps} element={<UpstreamMcpsPage />} />
          <Route path={routes.setting} element={<SettingsPage />} />
          {authed && <Route path="*" element={<NotFoundPage />} />}
        </Route>
        {!authed && <Route path="*" element={<NotFoundPage fullscreen />} />}
      </Routes>
      <Toaster timeout={3000} />
    </>
  )
}
