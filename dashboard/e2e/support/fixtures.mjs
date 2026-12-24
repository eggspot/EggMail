import { test as base, expect } from '@playwright/test';
import { REQUIRED_PURPOSES, createRecipientDomain, createVerifiedDomain, publishDomainRecords, sendViaApi, unique } from '../../../web-shared/e2e/mailSetup.mjs';
import { attachServerLogOnFailure, watchForProblems } from '../../../web-shared/e2e/pageProblems.mjs';
import { ADMIN_PASSWORD, ADMIN_USER, startStack } from '../../../web-shared/e2e/stack.mjs';

export { ADMIN_PASSWORD, ADMIN_USER, REQUIRED_PURPOSES, attachServerLogOnFailure, createRecipientDomain, createVerifiedDomain, expect, publishDomainRecords, sendViaApi, unique };

export const test = base.extend({
  attachServerLog: [
    async ({ stack }, use, testInfo) => {
      await use();
      await attachServerLogOnFailure(testInfo, stack);
    },
    { auto: true },
  ],

  stack: [
    async ({}, use) => {
      const stack = await startStack();
      await use(stack);
      await stack.stop();
    },
    { scope: 'worker', timeout: 180_000 },
  ],

  baseURL: async ({ stack }, use) => {
    await use(stack.baseURL);
  },

  admin: [
    async ({ stack }, use) => {
      await use(await stack.signedIn());
    },
    { scope: 'worker' },
  ],

  tenant: async ({ admin }, use) => {
    await use(await admin.ok('POST', '/api/v1/admin/tenants', { name: unique('Tenant ') }));
  },

  allowProblems: async ({}, use) => {
    await use([]);
  },

  problems: [
    async ({ page, allowProblems }, use) => {
      const unexpected = await watchForProblems(page);
      await use();
      expect(await unexpected(allowProblems), 'console errors, page errors and CSP violations').toEqual([]);
    },
    { auto: true },
  ],

  adminPage: async ({ page, context, stack, admin, tenant }, use) => {
    await context.addCookies([admin.sessionCookie(stack.baseURL)]);
    await page.addInitScript((id) => {
      const isTheDashboard = window === window.top;
      if (isTheDashboard && !sessionStorage.getItem('eggmail.tenant')) sessionStorage.setItem('eggmail.tenant', id);
    }, tenant.id);
    await use(page);
  },
});

export async function signInThroughForm(page, baseURL, user = ADMIN_USER, password = ADMIN_PASSWORD) {
  await page.goto(`${baseURL}/`);
  await page.getByLabel('User').fill(user);
  await page.getByLabel('Password').fill(password);
  await page.getByRole('button', { name: 'Sign in' }).click();
}

export async function openForm(page, name) {
  await page.getByRole('button', { name, exact: true }).first().click();
  await expect(page.getByRole('dialog')).toBeVisible();
}

export async function rowAction(row, name) {
  await row.getByRole('button', { name: /^Actions for / }).click();
  await row.page().getByRole('menuitem', { name, exact: true }).click();
}

export const accountOf = (page, user = '') => page.getByRole('button', { name: `Account of ${user}` });
