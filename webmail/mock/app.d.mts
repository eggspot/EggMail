import type { Contact } from '../src/api/types';

export interface MockMessage {
  id: string;
  threadId: string;
  folderId: string;
  subject: string | null;
  html: string | null;
  to: Contact[];
  isSeen: boolean;
  isFlagged: boolean;
  isAnswered: boolean;
  isDraft: boolean;
  files: { fileName: string; contentId: string | null; content: Uint8Array }[];
  draft: { to: string[]; cc: string[]; bcc: string[] } | null;
  keywords: string[];
  asksForReceipt: boolean;
  receiptAskedBy: string | null;
  isReceiptSent?: boolean;
}

export interface MockMailbox {
  id: string;
  address: string;
  permission: 'read' | 'send' | 'manage';
  messages: MockMessage[];
  approvals: { id: string; draftId: string }[];
  signature: { html: string; onNewMail: boolean; onReplies: boolean };
  labels: { id: string; name: string; color: string; keyword: string }[];
  rules: { name: string; enabled: boolean; order: number; rule: Record<string, unknown> }[];
  templates: { name: string; subject: string; html: string }[];
  senders: { sender: string; isTrusted: boolean }[];
  timers: { messageId: string; kind: 'snooze' | 'send'; dueAt: string }[];
  held: { id: string }[];
  autoReply?: Record<string, unknown>;
  forwarding?: { addresses: string[]; keepsCopy: boolean };
  folder(roleOrName: string): { id: string };
  get(id: string): MockMessage | undefined;
  add(message: Record<string, unknown>): MockMessage;
  move(message: MockMessage, folderId: string): void;
  remove(message: MockMessage): void;
  announce(): void;
}

export interface MockUser {
  id: string;
  name: string;
  mailboxIds: string[];
  secondFactors: { id: string; name: string }[];
}

export interface MockStream {
  writeHead: (status: number, headers: Record<string, string>) => void;
  write: (text: string) => void;
  on: (event: string, listener: () => void) => void;
  end: () => void;
}

export interface MockState {
  sessions: Map<string, { user: MockUser }>;
  mailboxes: MockMailbox[];
  agents: { id: string; name: string }[];
  users: MockUser[];
  contacts: { name: string; emails: { value: string }[] }[];
  calendars: { name: string; color: string }[];
  events: { summary: string | null; recurrence: string | null; attendees: { address: string }[]; startsAt: string; leftOut?: string[] }[];
  sharedCalendars: { id: string; name: string; access: string }[];
  shares: Map<string, { name: string; canWrite: boolean }[]>;
  preferences: { undoSeconds: number };
  waitingForGroups: { id: string }[];
  receive(message: { from: Contact; subject: string; text: string }): MockMessage;
  follow(user: MockUser, response: MockStream): void;
}

export class MockApp {
  constructor(options?: { dist?: string; hurry?: number; latency?: number });
  state: MockState;
  listen(port?: number, host?: string): Promise<number>;
  close(): Promise<void>;
}

export const APP_POLICY: string;
export const FRAME_POLICIES: Record<string, string>;
