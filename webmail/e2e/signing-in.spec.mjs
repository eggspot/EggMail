import { PASSWORD, expect, test } from './support/fixtures.mjs';

async function fillIn(page, { signIn }, user, password) {
  await page.getByLabel(signIn.user).fill(user);
  await page.getByLabel(signIn.password, { exact: true }).fill(password);
  await page.getByRole('button', { name: signIn.submit, exact: true }).click();
}

test('a person signs in, stays signed in, and signs out', async ({ page, context, texts, person, mailbox, baseURL }) => {
  await page.goto('/mail/');
  await fillIn(page, texts, person.userName, 'not-the-password');
  await expect(page.getByText(texts.signIn.wrong)).toBeVisible();
  await fillIn(page, texts, person.userName, PASSWORD);
  await expect(page).toHaveURL(`${baseURL}/mail/${mailbox.id}/inbox`);
  await expect(page.getByText(texts.list.empty.inbox.title)).toBeVisible();

  const cookie = (await context.cookies()).find(({ name }) => name === 'eggmail_session');
  expect(cookie).toMatchObject({ httpOnly: true, sameSite: 'Strict' });
  const days = (cookie.expires - Date.now() / 1000) / 86_400;
  expect(days).toBeGreaterThan(29);
  expect(await page.evaluate(() => JSON.stringify([localStorage, sessionStorage, document.cookie]))).not.toMatch(/csrf|eggmail_session/i);

  await page.goto('/mail/settings/general');
  await page.getByRole('button', { name: texts.signIn.signOut }).click();
  await expect(page.getByRole('button', { name: texts.signIn.submit, exact: true })).toBeVisible();
  expect((await page.request.get('/api/v1/me')).status()).toBe(401);
});

test('a session that ended elsewhere asks again and keeps what was being written', async ({ page, texts, mail, person, stack }) => {
  await mail.open();
  const composer = await mail.compose({ to: 'someone@example.com', subject: 'Half a thought', text: 'Not finished' });
  await expect(composer.getByRole('status')).toBeVisible();
  const cookies = await page.context().cookies();
  const cookie = cookies.find(({ name }) => name === 'eggmail_session');
  const me = await (await page.request.get('/api/v1/me')).json();
  await fetch(`${stack.baseURL}/api/v1/session`, {
    method: 'DELETE',
    headers: { cookie: `eggmail_session=${cookie.value}`, 'x-csrf-token': me.csrfToken },
  });
  await page.keyboard.type(', and more');
  await expect(page.getByRole('heading', { name: texts.signIn.again, exact: true })).toBeVisible();
  await expect(page.getByLabel(texts.signIn.user)).toHaveValue(person.userName);
  await page.getByLabel(texts.signIn.password, { exact: true }).fill(PASSWORD);
  await page.getByRole('button', { name: texts.signIn.submit, exact: true }).click();
  await expect(composer.getByText('Not finished, and more')).toBeVisible();
});

test('a temporary password has to be replaced first', async ({ page, texts, office }) => {
  const { userName, password } = await office.addPerson({ password: null });
  let isTemporary = true;
  await page.route('**/api/v1/me', async (route) => {
    const response = await route.fetch();
    const me = await response.json();
    await route.fulfill({ response, json: { ...me, mustChangePassword: isTemporary && response.ok() } });
  });
  await page.route('**/api/v1/me/password', async (route) => {
    isTemporary = false;
    await route.continue();
  });
  await page.goto('/mail/');
  await fillIn(page, texts, userName, password);
  await expect(page.getByText(texts.password.title)).toBeVisible();
  await page.getByLabel(texts.password.current, { exact: true }).fill(password);
  await page.getByLabel(texts.password.next, { exact: true }).fill(PASSWORD);
  await page.getByLabel(texts.password.again, { exact: true }).fill(PASSWORD);
  await page.getByRole('button', { name: texts.password.submit }).click();
  await expect(page.getByRole('heading', { name: texts.noMailbox.title })).toBeVisible();
});

test('an administrator is sent to the dashboard and sees nobody’s mail', async ({ page, context, texts, admin, stack }) => {
  await context.addCookies([admin.sessionCookie(stack.baseURL)]);
  await page.goto('/mail/');
  await expect(page.getByText(texts.administrator.title)).toBeVisible();
  expect((await page.request.get('/api/v1/mail/mailboxes')).status()).toBe(403);
});
