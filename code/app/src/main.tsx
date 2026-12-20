import React from "react"
import ReactDOM from "react-dom/client"
import { QueryClientProvider } from "@tanstack/react-query"
import { BrowserRouter } from "react-router-dom"

import { AppRouter } from "@/app/router"
import { ThemeProvider } from "@/lib/theme"
import { createQueryClient } from "@/lib/query-client"
import { ManagedClerkProvider } from "@/features/auth/managed-clerk"

import "@/lib/i18n"
import "@/index.css"

const container = document.getElementById("root")

if (!container) {
  throw new Error("Root container #root is missing from index.html")
}

// One client per page load: server state is cached across navigations and the
// policy (retry, no refetch on focus) lives in `createQueryClient`.
const queryClient = createQueryClient()

ReactDOM.createRoot(container).render(
  <React.StrictMode>
    <QueryClientProvider client={queryClient}>
      <ThemeProvider>
        <BrowserRouter>
          <ManagedClerkProvider><AppRouter /></ManagedClerkProvider>
        </BrowserRouter>
      </ThemeProvider>
    </QueryClientProvider>
  </React.StrictMode>
)
