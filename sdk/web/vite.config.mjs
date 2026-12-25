import { fileURLToPath } from 'node:url';
import { defineConfig } from 'vite';
import { looks } from './scripts/looks.mjs';

const ui = fileURLToPath(new URL('../../web-shared/ui', import.meta.url));

export default defineConfig({
  plugins: [looks()],
  oxc: { jsx: { runtime: 'automatic', importSource: 'eggmail-ui', development: false } },
  resolve: { alias: { 'eggmail-ui': ui } },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    target: 'es2022',
    assetsInlineLimit: 0,
    lib: { entry: 'src/eggmail.ts', formats: ['es'], fileName: 'eggmail' },
  },
  test: {
    environment: 'jsdom',
    include: ['tests/**/*.test.ts'],
    testTimeout: 60_000,
    restoreMocks: true,
  },
});
