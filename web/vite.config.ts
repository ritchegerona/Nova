import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';

// Dev: the Vite server fronts the Rust agent so a browser sees one origin
// (the WebSocket gate rejects non-loopback Origins, and same-origin keeps the
// loopback default rule satisfied without a token in development).
//
// Prod: `npm run build` emits `dist/`, which the Rust server serves directly as
// its static root (`[web] asset_root` / `web/dist`).
export default defineConfig({
  plugins: [react()],
  build: {
    outDir: 'dist',
    sourcemap: false,
  },
  server: {
    port: 5173,
    proxy: {
      '/api': {
        target: 'http://127.0.0.1:8787',
        changeOrigin: false,
      },
      '/ws': {
        target: 'ws://127.0.0.1:8787',
        ws: true,
      },
    },
  },
});