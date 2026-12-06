/// <reference types="vite/client" />

interface ImportMetaEnv {
  readonly VITE_API_BASE?: string
  readonly VITE_PORTAL_URL?: string
  readonly VITE_PORTAL_LABEL?: string
}

interface ImportMeta {
  readonly env: ImportMetaEnv
}
