import { buildUrl, http, request, upload } from '../../../web-shared/client';
import type { UploadOptions } from '../../../web-shared/client';
import type {
  Agent,
  AgentActivity,
  Approval,
  AppPassword,
  Capabilities,
  ChangedMessage,
  Changes,
  ClientSettings,
  ConsentQuestion,
  Contact,
  Conversation,
  Folder,
  Grant,
  ImapAccount,
  LinkedServer,
  LinkRequest,
  Listing,
  Mailbox,
  MailboxMember,
  MailChange,
  MailImport,
  Me,
  Message,
  MessageSummary,
  OutgoingMessage,
  SavedDraft,
  SearchQuery,
  Signature,
  Target,
  Upload,
} from './types';

export * from '../../../web-shared/client';

const mailbox = (id: string) => `mail/mailboxes/${id}`;
const allItems = async <T>(listing: Promise<Listing<T>>) => (await listing).items;

export const session = {
  me: () => request<Me>('GET', 'me', { skipUnauthorizedHandler: true }),
  capabilities: () => request<Capabilities>('GET', 'capabilities', { skipUnauthorizedHandler: true }),
  signIn: (user: string, password: string, remember: boolean) =>
    request<unknown>('POST', 'session', { body: { user, password, remember }, skipUnauthorizedHandler: true }),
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
