import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';

const mock = `http://127.0.0.1:${process.env.MOCK_PORT || '8788'}`;

export default defineConfig({
  base: '/mail/',
  oxc: { jsx: { runtime: 'automatic', importSource: 'eggmail-ui', development: false } },
  resolve: { alias: { 'eggmail-ui': fileURLToPath(new URL('../web-shared/ui', import.meta.url)) } },
  server: {
    port: 5174,
    fs: { allow: ['..'] },
    proxy: { '/api': mock, '/readyz': mock },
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
    environmentOptions: { jsdom: { url: 'http://localhost/mail/' } },
    include: ['tests/**/*.test.{ts,tsx,mjs}'],
    setupFiles: ['tests/setup.ts'],
    testTimeout: 60_000,
    restoreMocks: true,
    css: false,
  },
});
