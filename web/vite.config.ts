import { defineConfig } from 'vitest/config';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

// The daemon listens on 127.0.0.1:7878 by default. In development Vite serves the UI on
// :5173 and forwards /api and /ws to it; the daemon accepts that origin out of the box.
const daemon = process.env.OPENLUMEN_DAEMON ?? '127.0.0.1:7878';

export default defineConfig({
  plugins: [react(), tailwindcss()],
  server: {
    proxy: {
      '/api': { target: `http://${daemon}`, changeOrigin: true },
      '/ws': { target: `ws://${daemon}`, ws: true, changeOrigin: true },
    },
  },
  test: { environment: 'node', include: ['src/**/*.test.ts'] },
});
