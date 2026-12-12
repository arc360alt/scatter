import react from '@vitejs/plugin-react'
import { defineConfig, loadEnv } from 'vite'

const LOCAL_API_URL = 'http://localhost:9189'
const PRODUCTION_API_URL = 'https://scapi.neokit.org'

// https://vite.dev/config/
export default defineConfig(({ mode }) => {
  // '' prefix = load every variable (from .env files and the real environment), not just VITE_*.
  const env = loadEnv(mode, process.cwd(), '')

  // Vercel sets VERCEL_ENV for production and preview builds (and "development" under
  // `vercel dev`, which should keep using the local server). VITE_API_URL overrides both.
  const onVercel = env.VERCEL_ENV === 'production' || env.VERCEL_ENV === 'preview'
  const apiUrl = env.VITE_API_URL || (onVercel ? PRODUCTION_API_URL : LOCAL_API_URL)

  return {
    plugins: [react()],
    define: {
      __SCATTER_API_URL__: JSON.stringify(apiUrl),
    },
  }
})
