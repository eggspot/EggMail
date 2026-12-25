import { describe, expect, it } from 'vitest';
import { fireEvent, screen, waitFor, within } from '@testing-library/dom';
import MailRules from '../src/pages/company/MailRules';
import Protection from '../src/pages/company/Protection';
import Quarantine from '../src/pages/company/Quarantine';
import { ACTION_NAMES, LOOKS, blankAction, blankCondition, describeRule } from '../src/lib/mailRules';
import type { RecordedCall } from './helpers';
import { json, mockFetch, problem, renderWithApp, rowAction } from './helpers';
import { held, legalNote, listed, policy } from './companyFixtures';

const RULES = '/api/v1/mail-rules';
const type = (label: string, value: string) => fireEvent.input(screen.getByLabelText(label), { target: { value } });
const choose = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const click = (name: string) => fireEvent.click(screen.getByRole('button', { name }));

describe('Mail rules page', () => {
  it('describes every kind of rule in words', () => {
    for (const { value } of LOOKS) expect(describeRule({ matches: 'all', conditions: [blankCondition(value)], actions: [], stops: false })).not.toContain('undefined');
    for (const { value } of ACTION_NAMES) expect(describeRule({ matches: 'all', conditions: [], actions: [blankAction(value)], stops: false })).toMatch(/^Every message: \S/);
    expect(describeRule(legalNote.rule)).toBe('Crosses the border of the company: yes: add a text at the end');
  });

  it('writes a rule with a condition and an action', async () => {
    const m = mockFetch({ [`GET ${RULES}`]: listed([]), [`POST ${RULES}`]: ({ body }: RecordedCall) => json({ ...legalNote, ...(body as object) }, 201) });
    renderWithApp(() => <MailRules />);
    await screen.findByText('No rules yet');
    click('New rule');
    type('Name', 'Big files');
    choose('Look at', 'larger_than');
    type('Size in MiB', '20');
    choose('Then', 'copy_to');
    type('Addresses', 'archive@example.com');
    click('Save rule');
    expect(await screen.findByText('"Big files" was saved.')).toBeTruthy();
    expect(m.callsTo('POST', RULES)[0].body).toEqual({
      name: 'Big files',
      direction: 'incoming',
      enabled: true,
      order: 0,
      rule: {
        matches: 'all',
        conditions: [{ look: 'larger_than', bytes: 20 * 1024 * 1024 }],
        actions: [{ do: 'copy_to', addresses: ['archive@example.com'] }],
        stops: false,
      },
    });
  });

  it('keeps what was typed while a condition is changed', async () => {
    mockFetch({ [`GET ${RULES}`]: listed([]) });
    renderWithApp(() => <MailRules />);
    await screen.findByText('No rules yet');
    click('New rule');
    const text = screen.getByLabelText('Text', { selector: 'input' }) as HTMLInputElement;
    fireEvent.input(text, { target: { value: 'boss' } });
    fireEvent.input(text, { target: { value: 'boss@' } });
    expect(text.isConnected).toBe(true);
    choose('Test', 'is');
    expect((screen.getByLabelText('Text', { selector: 'input' }) as HTMLInputElement).value).toBe('boss@');
  });

  it('changes the order one rule at a time', async () => {
    const second = { ...legalNote, id: 'r2', name: 'Second', order: 1 };
    const m = mockFetch({ [`GET ${RULES}`]: listed([legalNote, second]), [`PUT ${RULES}/:id`]: legalNote });
    renderWithApp(() => <MailRules />);
    fireEvent.click(await rowAction('Move Second up'));
    await waitFor(() => expect(m.calls.filter(({ method }) => method === 'PUT')).toHaveLength(2));
    const orders = m.calls.filter(({ method }) => method === 'PUT').map(({ path, body }) => [path, (body as { order: number }).order]);
    expect(orders).toEqual([[`${RULES}/r2`, 0], [`${RULES}/r1`, 1]]);
  });
});

describe('Protection page', () => {
  const saveIn = (form: string) => fireEvent.click(within(screen.getByRole('form', { name: form })).getByRole('button', { name: 'Save' }));

  it('saves the policy and shows a problem with the file types at its field', async () => {
    let refuses = true;
    const m = mockFetch({
      'GET /api/v1/policy': policy,
      'GET /api/v1/senders': listed([]),
      'PATCH /api/v1/policy': () => (refuses ? problem(400, 'validation_failed', { errors: [{ field: 'dangerousFileTypes', message: 'Use endings such as exe.' }] }) : policy),
    });
    renderWithApp(() => <Protection />);
    type((await screen.findByLabelText('Dangerous file types')) && 'Dangerous file types', 'exe, js; vbs');
    saveIn('Dangerous files');
    expect(await screen.findByText('Use endings such as exe.')).toBeTruthy();
    refuses = false;
    saveIn('Dangerous files');
    expect(await screen.findByText(/Saved\. It applies/)).toBeTruthy();
    expect(m.callsTo('PATCH', '/api/v1/policy')[1].body).toEqual({ dangerousFileTypes: ['exe', 'js', 'vbs'] });
    choose('People may forward their mail', 'company');
    expect(screen.getByText('Not saved yet: 1 change')).toBeTruthy();
    saveIn('Forwarding and outside mail');
    await waitFor(() => expect(m.callsTo('PATCH', '/api/v1/policy')).toHaveLength(3));
    expect(m.callsTo('PATCH', '/api/v1/policy')[2].body).toEqual({ forwarding: 'company' });
  });

  it('blocks a sender and takes it off the list again', async () => {
    const stored: unknown[] = [];
    mockFetch({
      'GET /api/v1/policy': policy,
      'GET /api/v1/senders': () => listed(stored),
      'POST /api/v1/senders': ({ body }: RecordedCall) => {
        stored.push({ id: 's1', createdAt: '2026-10-01T09:00:00.000Z', ...(body as object) });
        return json(stored[0], 201);
      },
      'DELETE /api/v1/senders/:id': () => {
        stored.pop();
        return undefined;
      },
    });
    renderWithApp(() => <Protection />);
    await screen.findByText('Nobody on the list');
    type('Address or domain', 'casino.example');
    click('Add');
    expect(await screen.findByText('casino.example is blocked.')).toBeTruthy();
    fireEvent.click(await screen.findByRole('button', { name: 'Remove casino.example' }));
    expect(await screen.findByText('casino.example was taken off the list.')).toBeTruthy();
    expect(await screen.findByText('Nobody on the list')).toBeTruthy();
  });
});

describe('Quarantine page', () => {
  it('delivers a message with a virus only after the word was typed', async () => {
    const m = mockFetch({ 'GET /api/v1/quarantine': listed([held]), 'POST /api/v1/quarantine/:id/release': undefined });
    renderWithApp(() => <Quarantine />);
    expect((await screen.findByRole('table', { name: 'Held mail' })).textContent).toContain('Eicar-Test-Signature');
    fireEvent.click(await rowAction('Deliver Your invoice'));
    const dialog = await screen.findByRole('dialog');
    const deliver = within(dialog).getByRole('button', { name: 'Deliver' }) as HTMLButtonElement;
    expect(deliver.disabled).toBe(true);
    fireEvent.input(within(dialog).getByRole('textbox'), { target: { value: 'deliver' } });
    await waitFor(() => expect(deliver.disabled).toBe(false));
    fireEvent.click(deliver);
    expect(await screen.findByText('"Your invoice" was delivered to anna@example.com.')).toBeTruthy();
    expect(m.callsTo('POST', '/api/v1/quarantine/h1/release')).toHaveLength(1);
  });

  it('delivers mail a rule held without a word, and deletes after a question', async () => {
    const m = mockFetch({ 'GET /api/v1/quarantine': listed([{ ...held, reason: 'company_rule' }]), 'DELETE /api/v1/quarantine/:id': undefined });
    renderWithApp(() => <Quarantine />);
    fireEvent.click(await rowAction('Deliver Your invoice'));
    expect(within(await screen.findByRole('dialog')).queryByRole('textbox')).toBeNull();
    click('Cancel');
    fireEvent.click(await rowAction('Delete Your invoice'));
    fireEvent.click(within(await screen.findByRole('dialog')).getByRole('button', { name: 'Delete' }));
    expect(await screen.findByText('"Your invoice" was deleted.')).toBeTruthy();
    expect(m.callsTo('DELETE', '/api/v1/quarantine/h1')).toHaveLength(1);
  });
});
