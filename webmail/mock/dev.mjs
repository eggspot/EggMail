#!/usr/bin/env node
import { spawn } from 'node:child_process';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(fileURLToPath(import.meta.url), '..', '..');
const port = process.env.MOCK_PORT || '8788';
const env = { ...process.env, PORT: port, MOCK_PORT: port };
const start = (...path) => spawn(process.execPath, [join(root, ...path)], { cwd: root, env, stdio: 'inherit' });

const children = [start('mock', 'server.mjs'), start('node_modules', 'vite', 'bin', 'vite.js')];
const stop = () => children.forEach((child) => child.kill('SIGTERM'));
process.on('SIGINT', stop);
process.on('SIGTERM', stop);
for (const child of children) {
  child.on('exit', (code) => {
    stop();
    process.exit(code ?? 0);
  });
}
