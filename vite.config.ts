import react from '@vitejs/plugin-react';
import { defineConfig } from 'vitest/config';
import tauriConfig from './src-tauri/tauri.conf.json' with { type: 'json' };

const devCsp = tauriConfig.app.security.devCsp;

// Tauri expects a fixed dev port and does not watch Rust sources through Vite.
export default defineConfig({
  plugins: [react()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    headers: devCsp ? { 'Content-Security-Policy': devCsp } : undefined,
    watch: {
      ignored: ['**/src-tauri/**'],
    },
  },
  test: {
    environment: 'jsdom',
    setupFiles: './src/test/setup.ts',
    globals: true,
  },
});
