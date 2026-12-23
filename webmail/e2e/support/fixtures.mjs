import { test as base, expect } from '@playwright/test';
import { attachServerLogOnFailure, watchForProblems } from '../../../web-shared/e2e/pageProblems.mjs';
import { startStack } from '../../../web-shared/e2e/stack.mjs';
import { en } from '../../src/i18n/en.ts';
import { vi } from '../../src/i18n/vi.ts';
import { Office, PASSWORD } from './office.mjs';

export { expect, PASSWORD };

export const test = base.extend({
  stack: [
    async ({}, use) => {
      const stack = await startStack({ name: 'webmail' });
      await use(stack);
      await stack.stop();
    },
    { scope: 'worker', timeout: 180_000 },
  ],

  admin: [
    async ({ stack }, use) => {
      await use(await stack.signedIn());
    },
    { scope: 'worker' },
  ],

  attachServerLog: [
    async ({ stack }, use, testInfo) => {
      await use();
      await attachServerLogOnFailure(testInfo, stack);
    },
    { auto: true },
  ],

  baseURL: async ({ stack }, use) => {
    await use(stack.baseURL);
  },

  texts: async ({ locale }, use) => {
    await use(locale.startsWith('vi') ? vi : en);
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

  office: async ({ stack, admin }, use) => {
    await use(await Office.open(stack, admin));
  },

  person: async ({ office }, use) => {
    await use(await office.addPerson({ role: 'tenant' }));
  },

  mailbox: async ({ office, person }, use) => {
    await use(await office.addMailbox('lan', 'Lan Phạm', [[person, 'manage']]));
  },

  signIn: async ({ context, stack }, use) => {
    await use(async ({ userName }) => {
      const client = await stack.signedIn(userName, PASSWORD);
      await context.addCookies([client.sessionCookie(stack.baseURL)]);
      return client;
    });
  },

  mail: async ({ page, texts, mailbox, person, signIn }, use) => {
    await signIn(person);
    await use(new MailPages(page, texts, mailbox));
  },
});

class MailPages {
  constructor(page, texts, mailbox) {
    this.page = page;
    this.texts = texts;
    this.mailbox = mailbox;
  }

  row(subject) {
    return this.page.getByRole('link', { name: subject });
  }

  async open(view = 'inbox') {
    await this.page.goto(`/mail/${this.mailbox.id}/${view}`);
    await expect(this.page.getByRole('region', { name: this.texts.list.label })).toBeVisible();
  }

  async read(subject) {
    await this.row(subject).click();
    await expect(this.page.getByRole('heading', { level: 1, name: subject })).toBeVisible();
  }

  action(name) {
    return this.page.getByRole('toolbar', { name: this.texts.actions.label }).getByRole('button', { name, exact: true });
  }

  frameOf(sender) {
    return this.page.frameLocator(`iframe[title="${this.texts.reader.frameTitle(sender)}"]`);
  }

  get composer() {
    return this.page.getByRole('dialog').filter({ has: this.page.getByRole('textbox', { name: this.texts.composer.message }) });
  }

  async compose({ to, subject, text }) {
    const { composer: words, compose } = this.texts;
    await this.page.getByRole('button', { name: compose, exact: true }).filter({ visible: true }).first().click();
    const { composer } = this;
    await composer.getByRole('combobox', { name: `${words.to}: ${words.addRecipient}` }).fill(to);
    await composer.getByLabel(words.subject, { exact: true }).fill(subject);
    await composer.getByRole('textbox', { name: words.message }).click();
    await this.page.keyboard.press('Control+Home');
    await this.page.keyboard.type(text);
    return composer;
  }

  async send(composer = this.composer, action = this.texts.composer.send) {
    await composer.getByRole('button', { name: action, exact: true }).filter({ visible: true }).click();
    await expect(composer).toBeHidden();
  }
}
