#!/usr/bin/env node
import { fileURLToPath } from 'node:url';
import { createMockServer } from './app.mjs';

export { createMockServer };

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const app = await createMockServer();
  const port = await app.listen(Number(process.env.PORT || 8787), process.env.HOST || '127.0.0.1');
  const o = app.options;
  console.log(`EggMail mock API on http://${process.env.HOST || '127.0.0.1'}:${port}`);
  console.log(`  history=${o.history} backend=${o.backend} warnings=[${o.warnings.join(',')}] notReady=${o.notReady}`);
  console.log('  sign in: admin / eggmail (all tenants)  or  tenant / eggmail (Acme Corp)');
}
