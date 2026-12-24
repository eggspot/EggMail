import type { Domain, Mailbox } from '../src/api/types';

export const GIB = 1024 ** 3;

export const mailbox: Mailbox = {
  id: 'mb1',
  domainId: 'd1',
  address: 'hello@example.com',
  displayName: 'Acme Corp',
  status: 'active',
  quotaBytes: null,
  dailySendLimit: null,
  createdAt: '2026-10-01T09:00:00.000Z',
  deletedAt: null,
  aliases: ['info@example.com'],
  members: [{ userId: 'u_mai', userName: 'mai', permission: 'send' }],
};

export const domains = [
  { id: 'd1', name: 'example.com', status: 'verified' },
  { id: 'd2', name: 'example.org', status: 'pending' },
] as Domain[];

export const people = [
  { id: 'u_mai', userName: 'mai', role: 'member', tenantId: 't_1', enabled: true, createdAt: '2026-10-01T09:00:00.000Z' },
  { id: 'u_lan', userName: 'lan', role: 'tenant', tenantId: 't_1', enabled: true, createdAt: '2026-10-01T09:00:00.000Z' },
];
