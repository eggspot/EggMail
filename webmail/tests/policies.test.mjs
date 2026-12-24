// @vitest-environment node
import { readFileSync } from 'node:fs';
import { describe, expect, it } from 'vitest';
import { APP_POLICY, FRAME_POLICIES } from '../mock/app.mjs';

const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), 'utf8');
const server = ['web.rs', 'web/dashboard.rs'].map((name) => read(`../src/eggmail-server/src/${name}`)).join('\n');
const written = server.replace(/\\\r?\n\s*/g, '');

describe('the policies of the pages', () => {
  it('are the same in the mock and on the server', () => {
    expect(written).toContain(APP_POLICY);
    for (const policy of Object.values(FRAME_POLICIES)) expect(written).toContain(policy);
  });

  it.each(Object.entries(FRAME_POLICIES))('let %s run no script and send nothing', (path, policy) => {
    expect(policy).toContain("default-src 'none'");
    expect(policy).toContain("form-action 'none'");
    expect(policy).toContain("frame-ancestors 'self'");
    expect(policy).not.toMatch(/script-src|connect-src/);
    expect(read(`public/${path.replace('/mail/', '')}`)).not.toMatch(/<script|<link|\son\w+=/);
  });
});
