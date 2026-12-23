import { defineConfig } from 'vite';

const mockPort = process.env.MOCK_PORT || '8787';

export default defineConfig({
  oxc: { jsx: { runtime: 'automatic', importSource: 'preact' } },
  server: {
    port: 5173,
    fs: { allow: ['..'] },
    proxy: {
      '/api': `http://127.0.0.1:${mockPort}`,
      '/healthz': `http://127.0.0.1:${mockPort}`,
      '/readyz': `http://127.0.0.1:${mockPort}`,
    },
  },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: 'es2022',
    sourcemap: false,
    assetsInlineLimit: 0,
    cssCodeSplit: true,
    modulePreload: { polyfill: false },
  },
  test: {
    environment: 'jsdom',
    include: ['tests/**/*.test.{ts,tsx,mjs}'],
    setupFiles: ['tests/setup.ts'],
    restoreMocks: true,
    css: false,
  },
});
