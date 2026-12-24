import { account } from '../../../web-shared/account';
import { buildUrl, http, request, upload } from '../../../web-shared/client';
import type { UploadOptions } from '../../../web-shared/client';
import type {
  AddressBook,
  Agent,
  AgentActivity,
  Approval,
  AppPassword,
  AutoReply,
  BusyPerson,
  Calendar,
  CalendarEntry,
  CalendarEvent,
  Capabilities,
  Card,
  CardBody,
  ChangedMessage,
  Changes,
  ClientSettings,
  CompanyRules,
  ConsentQuestion,
  Contact,
  Conversation,
  DirectoryEntry,
  EventBody,
  EventPart,
  Folder,
  Forwarding,
  Grant,
  HeldMail,
  ImapAccount,
  Invitation,
  InvitationReply,
  Label,
  LabelColor,
  LinkedServer,
  LinkRequest,
  Listing,
  Mailbox,
  MailboxMember,
  MailChange,
  MailImport,
  MailTimer,
  Me,
  Message,
  MessageSummary,
  OutgoingMessage,
  PersonPreferences,
  Rule,
  RuleBody,
  SavedDraft,
  SearchQuery,
  SenderEntry,
  SharedPerson,
  SharingChange,
  Signature,
  Target,
  Template,
  Upload,
} from './types';

export * from '../../../web-shared/client';

const MOST_CONTACTS = 1000;

interface Imported {
  imported: number;
  skipped: number;
}

const mailbox = (id: string) => `mail/mailboxes/${id}`;
const allItems = async <T>(listing: Promise<Listing<T>>) => (await listing).items;

export const session = {
  me: () => request<Me>('GET', 'me', { skipUnauthorizedHandler: true }),
  capabilities: () => request<Capabilities>('GET', 'capabilities', { skipUnauthorizedHandler: true }),
  signIn: account.signIn,
  signOut: () => request<void>('DELETE', 'session', { skipUnauthorizedHandler: true }),
  externalSignInAddress: (returnTo: string, remember: boolean) =>
    buildUrl('session/oidc', { returnTo, remember: remember || undefined }),
  changePassword: (currentPassword: string, newPassword: string) =>
    http.post<void>('me/password', { currentPassword, newPassword }),
};

export const mail = {
  eventsAddress: () => buildUrl('mail/events'),
  mailboxes: () => allItems(http.get<Listing<Mailbox>>('mail/mailboxes')),
  mailbox: (id: string) => http.get<Mailbox>(mailbox(id)),
  createMailbox: (address: string, displayName: string, userId: string) =>
    http.post<{ id: string; address: string }>('mailboxes', {
      address,
      displayName,
      members: [{ userId, permission: 'manage' }],
    }),

  members: (id: string) => allItems(http.get<Listing<MailboxMember>>(`${mailbox(id)}/members`)),
  signature: (id: string) => http.get<Signature>(`${mailbox(id)}/signature`),
  saveSignature: (id: string, signature: Signature) => http.put<Signature>(`${mailbox(id)}/signature`, signature),
  contacts: (id: string, q: string, signal?: AbortSignal) =>
    allItems(http.get<Listing<Contact>>(`${mailbox(id)}/contacts`, { q, limit: 8 }, signal)),

  folders: (id: string) => allItems(http.get<Listing<Folder>>(`${mailbox(id)}/folders`)),
  createFolder: (id: string, name: string) => http.post<Folder>(`${mailbox(id)}/folders`, { name }),
  renameFolder: (id: string, folderId: string, name: string) =>
    http.patch<Folder>(`${mailbox(id)}/folders/${folderId}`, { name }),
  deleteFolder: (id: string, folderId: string) => http.del<void>(`${mailbox(id)}/folders/${folderId}`),
  emptyFolder: (id: string, folderId: string) =>
    http.post<{ deleted: number; hasMore: boolean }>(`${mailbox(id)}/folders/${folderId}/empty`),

  threads: (id: string, folderId: string, limit: number, cursor?: string | null, signal?: AbortSignal) =>
    http.get<Listing<Conversation>>(`${mailbox(id)}/threads`, { folderId, limit, cursor }, signal),
  thread: (id: string, threadId: string, folderId?: string, signal?: AbortSignal) =>
    http.get<{ id: string; messages: MessageSummary[] }>(`${mailbox(id)}/threads/${threadId}`, { folderId }, signal),
  messages: (id: string, query: SearchQuery, limit: number, cursor?: string | null, signal?: AbortSignal) =>
    http.get<Listing<MessageSummary>>(`${mailbox(id)}/messages`, { ...query, limit, cursor }, signal),
  message: (id: string, messageId: string, signal?: AbortSignal) =>
    http.get<Message>(`${mailbox(id)}/messages/${messageId}`, undefined, signal),
  rawAddress: (id: string, messageId: string) => buildUrl(`${mailbox(id)}/messages/${messageId}/raw`),
  attachmentAddress: (id: string, messageId: string, section: string) =>
    buildUrl(`${mailbox(id)}/messages/${messageId}/attachments/${encodeURIComponent(section)}`),

  update: async (id: string, target: Target, change: MailChange) =>
    (await http.post<{ changed: ChangedMessage[] }>(`${mailbox(id)}/messages/update`, { ...target, ...change })).changed,
  remove: (id: string, target: Target) => http.post<{ deleted: number }>(`${mailbox(id)}/messages/delete`, target),
  changes: (id: string, since: number) => http.get<Changes>(`${mailbox(id)}/changes`, { since }),

  addUpload: (id: string, file: Blob, fileName: string, options: UploadOptions) =>
    upload<Upload>('POST', `${mailbox(id)}/uploads`, file, { ...options, query: { fileName } }),
  removeUpload: (id: string, uploadId: string) => http.del<void>(`${mailbox(id)}/uploads/${uploadId}`),
  createDraft: (id: string, draft: OutgoingMessage) => http.post<SavedDraft>(`${mailbox(id)}/drafts`, draft),
  replaceDraft: (id: string, draftId: string, draft: OutgoingMessage) =>
    http.put<SavedDraft>(`${mailbox(id)}/drafts/${draftId}`, draft),
  send: (id: string, message: OutgoingMessage, idempotencyKey: string) =>
    http.post<{ id: string | null; threadId: string | null }>(`${mailbox(id)}/send`, message, {
      headers: { 'Idempotency-Key': idempotencyKey },
    }),

  snooze: (id: string, target: Target, until: string) =>
    allItems(http.post<Listing<MailTimer>>(`${mailbox(id)}/messages/snooze`, { ...target, until })),
  timers: (id: string) => allItems(http.get<Listing<MailTimer>>(`${mailbox(id)}/timers`)),
  sendLater: (id: string, draftId: string, sendAt: string) =>
    http.post<MailTimer>(`${mailbox(id)}/drafts/${draftId}/schedule`, { sendAt }),
  keepAsDraft: (id: string, draftId: string) => http.del<void>(`${mailbox(id)}/drafts/${draftId}/schedule`),
  answerReceipt: (id: string, messageId: string, isSent: boolean) =>
    http.post<void>(`${mailbox(id)}/messages/${messageId}/receipt`, { isSent }),
  unsubscribe: (id: string, messageId: string) => http.post<void>(`${mailbox(id)}/messages/${messageId}/unsubscribe`),
  invitation: (id: string, messageId: string) =>
    http.get<Invitation>(`${mailbox(id)}/messages/${messageId}/invitation`),
  answerInvitation: (id: string, messageId: string, answer: InvitationReply, language: 'en' | 'vi') =>
    http.post<void>(`${mailbox(id)}/messages/${messageId}/invitation`, { answer, language }),

  labels: (id: string) => allItems(http.get<Listing<Label>>(`${mailbox(id)}/labels`)),
  createLabel: (id: string, name: string, color: LabelColor) => http.post<Label>(`${mailbox(id)}/labels`, { name, color }),
  changeLabel: (id: string, labelId: string, change: { name?: string; color?: LabelColor }) =>
    http.patch<Label>(`${mailbox(id)}/labels/${labelId}`, change),
  removeLabel: (id: string, labelId: string) => http.del<void>(`${mailbox(id)}/labels/${labelId}`),

  templates: (id: string) => allItems(http.get<Listing<Template>>(`${mailbox(id)}/templates`)),
  createTemplate: (id: string, template: Omit<Template, 'id'>) =>
    http.post<Template>(`${mailbox(id)}/templates`, template),
  replaceTemplate: (id: string, { id: templateId, ...template }: Template) =>
    http.put<Template>(`${mailbox(id)}/templates/${templateId}`, template),
  removeTemplate: (id: string, templateId: string) => http.del<void>(`${mailbox(id)}/templates/${templateId}`),

  rules: (id: string) => allItems(http.get<Listing<Rule>>(`${mailbox(id)}/rules`)),
  createRule: (id: string, rule: RuleBody) => http.post<Rule>(`${mailbox(id)}/rules`, rule),
  replaceRule: (id: string, ruleId: string, rule: RuleBody) => http.put<Rule>(`${mailbox(id)}/rules/${ruleId}`, rule),
  removeRule: (id: string, ruleId: string) => http.del<void>(`${mailbox(id)}/rules/${ruleId}`),
  autoReply: (id: string) => http.get<AutoReply>(`${mailbox(id)}/auto-reply`),
  saveAutoReply: (id: string, reply: AutoReply) => http.put<AutoReply>(`${mailbox(id)}/auto-reply`, reply),
  forwarding: (id: string) => http.get<Forwarding>(`${mailbox(id)}/forwarding`),
  saveForwarding: (id: string, forwarding: Forwarding) => http.put<Forwarding>(`${mailbox(id)}/forwarding`, forwarding),
  senders: (id: string) => allItems(http.get<Listing<SenderEntry>>(`${mailbox(id)}/senders`)),
  addSender: (id: string, sender: string, isTrusted: boolean) =>
    http.post<SenderEntry>(`${mailbox(id)}/senders`, { sender, isTrusted }),
  removeSender: (id: string, senderId: string) => http.del<void>(`${mailbox(id)}/senders/${senderId}`),

  quarantine: (id: string) => allItems(http.get<Listing<HeldMail>>(`${mailbox(id)}/quarantine`)),
  releaseHeld: (id: string, messageId: string) => http.post<void>(`${mailbox(id)}/quarantine/${messageId}/release`),
  discardHeld: (id: string, messageId: string) => http.del<void>(`${mailbox(id)}/quarantine/${messageId}`),
  waitingForGroups: () => allItems(http.get<Listing<HeldMail>>('mail/moderation')),
  passToGroup: (messageId: string) => http.post<void>(`mail/moderation/${messageId}/release`),
  keepFromGroup: (messageId: string) => http.del<void>(`mail/moderation/${messageId}`),

  approvals: (id: string) => allItems(http.get<Listing<Approval>>(`${mailbox(id)}/approvals`)),
  approve: (id: string, approvalId: string, draftId: string) =>
    http.post<unknown>(`${mailbox(id)}/approvals/${approvalId}/send`, { draftId }),
  discardApproval: (id: string, approvalId: string) => http.post<void>(`${mailbox(id)}/approvals/${approvalId}/discard`),

  clientSettings: (id: string) => http.get<ClientSettings>(`${mailbox(id)}/client-settings`),
  appleProfileAddress: (id: string) => buildUrl(`${mailbox(id)}/apple-profile`),
  appPasswords: () => allItems(http.get<Listing<AppPassword>>('mail/app-passwords')),
  createAppPassword: (name: string) => http.post<AppPassword>('mail/app-passwords', { name }),
  removeAppPassword: (passwordId: string) => http.del<void>(`mail/app-passwords/${passwordId}`),

  imports: (id: string) => allItems(http.get<Listing<MailImport>>(`${mailbox(id)}/imports`)),
  importOf: (id: string, importId: string) => http.get<MailImport>(`${mailbox(id)}/imports/${importId}`),
  startImapImport: (id: string, account: ImapAccount) =>
    http.post<MailImport>(`${mailbox(id)}/imports`, { source: 'imap', ...account }),
  startFileImport: (id: string, name: string) =>
    http.post<MailImport>(`${mailbox(id)}/imports`, { source: 'file', name }),
  startMicrosoftImport: (id: string, returnTo: string, importId?: string) =>
    http.post<{ authorizationUrl: string }>(`${mailbox(id)}/imports/microsoft`, { returnTo, importId }),
  changeImport: (id: string, importId: string, step: 'pause' | 'resume' | 'cancel' | 'finish') =>
    http.post<MailImport>(`${mailbox(id)}/imports/${importId}/${step}`),
  runImportAgain: (id: string, importId: string, password: string) =>
    http.post<MailImport>(`${mailbox(id)}/imports/${importId}/run-again`, { password }),
  sendImportPart: (
    id: string,
    importId: string,
    part: { file: string; folder?: string; size: number; offset: number },
    content: Blob,
    options: UploadOptions,
  ) => upload<MailImport>('PUT', `${mailbox(id)}/imports/${importId}/content`, content, { ...options, query: part }),

  agents: () => allItems(http.get<Listing<Agent>>('mail/agents')),
  createAgent: (grant: Grant) => http.post<Agent>('mail/agents', grant),
  changeAgent: (agentId: string, grant: Partial<Grant>) => http.patch<Agent>(`mail/agents/${agentId}`, grant),
  removeAgent: (agentId: string) => http.del<void>(`mail/agents/${agentId}`),
  agentActivity: (agentId: string | undefined, limit: number) =>
    allItems(http.get<Listing<AgentActivity>>('mail/agent-activity', { agentId, limit })),
  consentQuestion: (query: string) => http.get<ConsentQuestion>(`mail/agent-consent?${query}`),
  allowAgent: (query: string, grant: Grant) =>
    http.post<{ redirectTo: string }>(`mail/agent-consent?${query}`, { decision: 'allow', grant }),
  denyAgent: (query: string) => http.post<{ redirectTo: string }>(`mail/agent-consent?${query}`, { decision: 'deny' }),

  linkRequest: (code: string) => http.get<LinkRequest>(`mail/link-requests/${encodeURIComponent(code)}`),
  refuseLink: (code: string) => http.del<void>(`mail/link-requests/${encodeURIComponent(code)}`),
  linkServer: (code: string, address: string) => http.post<LinkedServer>('mail/linked-servers', { code, address }),
  linkedServers: () => allItems(http.get<Listing<LinkedServer>>('mail/linked-servers')),
  removeLinkedServer: (serverId: string) => http.del<void>(`mail/linked-servers/${serverId}`),
};

type Preferences = PersonPreferences & { company: CompanyRules };

export const personal = {
  preferences: () => http.get<Preferences>('mail/preferences'),
  changePreferences: (change: Partial<PersonPreferences>) => http.patch<Preferences>('mail/preferences', change),
  pushKey: () => http.get<{ publicKey: string }>('mail/notifications/key'),
  subscribe: (subscription: { endpoint: string; p256dh: string; auth: string }) =>
    http.post<void>('mail/notifications/subscribe', subscription),
  unsubscribe: (endpoint: string) => http.post<void>('mail/notifications/unsubscribe', { endpoint }),

  contacts: (q: string, signal?: AbortSignal) =>
    allItems(http.get<Listing<Card>>('mail/contacts', { q, limit: MOST_CONTACTS }, signal)),
  createContact: (contact: CardBody) => http.post<Card>('mail/contacts', contact),
  replaceContact: (id: string, contact: CardBody) => http.put<Card>(`mail/contacts/${id}`, contact),
  removeContact: (id: string) => http.del<void>(`mail/contacts/${id}`),
  importContacts: (file: Blob) => upload<Imported>('POST', 'mail/contacts/import', file, { contentType: 'text/vcard' }),
  contactsFileAddress: () => buildUrl('mail/contacts/export'),
  directory: (q: string, signal?: AbortSignal) =>
    allItems(http.get<Listing<DirectoryEntry>>('mail/directory', { q, limit: MOST_CONTACTS }, signal)),

  addressBooks: () => allItems(http.get<Listing<AddressBook>>('mail/address-books')),
  sharing: (id: string) => http.get<{ people: SharedPerson[] }>(`mail/sharing/${id}`),
  share: (id: string, people: SharingChange[]) => http.put<{ people: SharedPerson[] }>(`mail/sharing/${id}`, { people }),
  leave: (id: string) => http.del<void>(`mail/sharing/${id}`),
  calendars: () => allItems(http.get<Listing<Calendar>>('mail/calendars')),
  createCalendar: (name: string, color: LabelColor) => http.post<Calendar>('mail/calendars', { name, color }),
  changeCalendar: (id: string, change: { name?: string; color?: LabelColor }) =>
    http.patch<Calendar>(`mail/calendars/${id}`, change),
  removeCalendar: (id: string) => http.del<void>(`mail/calendars/${id}`),
  importCalendar: (id: string, file: Blob) =>
    upload<Imported>('POST', `mail/calendars/${id}/import`, file, { contentType: 'text/calendar' }),
  calendarFileAddress: (id: string) => buildUrl(`mail/calendars/${id}/export`),

  entries: (from: string, to: string, signal?: AbortSignal) =>
    allItems(http.get<Listing<CalendarEntry>>('mail/calendar-events', { from, to }, signal)),
  findEntries: (q: string, signal?: AbortSignal) =>
    allItems(http.get<Listing<CalendarEntry>>('mail/calendar-events', { q }, signal)),
  event: (id: string, occurrence?: string | null) =>
    http.get<CalendarEvent>(`mail/calendar-events/${id}`, { occurrence }),
  createEvent: (event: EventBody) => http.post<CalendarEvent>('mail/calendar-events', event),
  changeEvent: (id: string, event: EventBody, part: EventPart) =>
    request<CalendarEvent>('PUT', `mail/calendar-events/${id}`, { body: event, query: { ...part } }),
  removeEvent: (id: string, part: EventPart, language: 'en' | 'vi') =>
    request<void>('DELETE', `mail/calendar-events/${id}`, { query: { ...part, language } }),
  busyTimes: (addresses: string[], from: string, to: string) =>
    allItems(http.get<Listing<BusyPerson>>('mail/free-busy', { addresses: addresses.join(), from, to })),
};
