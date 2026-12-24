export type Role = 'admin' | 'tenant' | 'member';

export interface Me {
  user: string;
  userId: string | null;
  role: Role;
  tenantId: string | null;
  tenantName?: string | null;
  csrfToken: string | null;
  mustChangePassword: boolean;
}

export type ImportSource = 'imap' | 'microsoft' | 'file';

export interface Capabilities {
  version: string;
  limits: { maxMessageBytes: number; maxRecipients: number };
  externalSignIn: { provider: string; displayName: string } | null;
  mailImport: { sources: ImportSource[]; partBytes: number } | null;
  aiAccess: { url: string | null; allowsRegistration: boolean } | null;
  linkedServers: { sharedDomain: string | null } | null;
}

export interface Listing<T> {
  items: T[];
  next_cursor: string | null;
}

export type Permission = 'read' | 'send' | 'manage';

export interface Mailbox {
  id: string;
  address: string;
  displayName: string;
  aliases: string[];
  permission: Permission;
  isShared: boolean;
  status: 'active' | 'suspended';
  quotaBytes: number;
  usedBytes: number;
  messageCount: number;
  unseenCount: number;
  changeSequence: number;
}

export interface MailboxMember {
  userName: string;
  permission: Permission;
  addedAt: string;
  isMe: boolean;
}

export type FolderRole = 'inbox' | 'sent' | 'drafts' | 'archive' | 'spam' | 'trash';

export interface Folder {
  id: string;
  role: FolderRole | null;
  name: string;
  messageCount: number;
  unseenCount: number;
  changeSequence: number;
}

export interface Contact {
  name?: string;
  address: string;
}

export interface Participant extends Contact {
  isMe: boolean;
}

export type DeliveryState = 'sending' | 'queued' | 'delayed' | 'delivered' | 'partly_delivered' | 'failed';

export interface MessageSummary {
  id: string;
  threadId: string;
  folderId: string;
  kind: 'received' | 'sent' | 'draft' | 'imported' | 'notice';
  receivedAt: string;
  sentAt: string | null;
  subject: string | null;
  from: Contact | null;
  recipients: Contact[];
  recipientCount: number;
  snippet: string;
  size: number;
  isSeen: boolean;
  isFlagged: boolean;
  isAnswered: boolean;
  isForwarded: boolean;
  isDraft: boolean;
  attachmentCount: number;
  deliveryState: DeliveryState | null;
  changeSequence: number;
}

export interface Conversation {
  id: string;
  folderId: string;
  latestAt: string;
  messageCount: number;
  folderMessageCount: number;
  unseenCount: number;
  participants: Participant[];
  isFlagged: boolean;
  hasDraft: boolean;
  hasAttachment: boolean;
  latest: MessageSummary;
}

export interface Attachment {
  section: string;
  fileName: string | null;
  contentType: string;
  size: number;
  isInline: boolean;
  contentId: string | null;
}

export interface Verdict {
  spf: string;
  spfDomain?: string;
  dkim: string;
  dkimDomain?: string;
  dmarc: string;
  dmarcPolicy?: string;
  arc: string;
  spamScore?: number;
  spamRequiredScore?: number;
  spamReason?: 'dmarc' | 'filter' | 'blocklist';
}

export interface RecipientDelivery {
  address: string;
  state: string;
  at?: string;
  code?: number;
  status?: string;
  reason?: string;
}

export type OriginalAction = 'reply' | 'forward';

export interface Original {
  id: string;
  action: OriginalAction;
}

export interface DraftState {
  to: string[];
  cc: string[];
  bcc: string[];
  original: Original | null;
}

export interface Message extends MessageSummary {
  sender: Contact | null;
  replyTo: Contact[];
  to: Contact[];
  cc: Contact[];
  bcc: Contact[];
  messageId: string | null;
  inReplyTo: string | null;
  references: string[];
  text: string | null;
  html: string | null;
  isTruncated: boolean;
  attachments: Attachment[];
  verdict: Verdict | null;
  delivery: { state: DeliveryState; recipients: RecipientDelivery[] } | null;
  draft: DraftState | null;
}

export interface Changes {
  nextSince: number;
  hasMore: boolean;
  needsResync: boolean;
  folders: Folder[];
  messages: MessageSummary[];
  removals: { messageId: string; folderId: string; wasMoved: boolean; changeSequence: number }[];
}

export type Target = { messageIds: string[] } | { threads: { folderId: string; ids: string[] } };

export interface MailChange {
  isSeen?: boolean;
  isFlagged?: boolean;
  moveToFolderId?: string;
}

export interface ChangedMessage {
  id: string;
  threadId: string;
  folderId: string;
  previousFolderId: string;
  isSeen: boolean;
  isFlagged: boolean;
  changeSequence: number;
}

export interface SearchQuery {
  q?: string;
  folderId?: string;
  from?: string;
  seen?: boolean;
  flagged?: boolean;
  attachment?: boolean;
  after?: string;
  before?: string;
  includeDiscarded?: boolean;
}

export type AttachmentSource =
  | { uploadId: string; contentId?: string }
  | { messageId: string; section: string; contentId?: string };

export interface OutgoingMessage {
  from?: string;
  to: string[];
  cc: string[];
  bcc: string[];
  subject: string;
  html: string;
  attachments: AttachmentSource[];
  original?: Original;
  draftId?: string;
}

export interface SavedDraft extends MessageSummary {
  attachments: Attachment[];
}

export interface Upload {
  id: string;
  fileName: string;
  contentType: string;
  size: number;
  expiresAt: string;
}

export interface Signature {
  html: string;
  onNewMail: boolean;
  onReplies: boolean;
}

export interface AppPassword {
  id: string;
  name: string;
  createdAt: string;
  lastUsedAt: string | null;
  password?: string;
}

export interface ServerSettings {
  host: string;
  port: number;
  security: 'tls';
}

export interface ClientSettings {
  address: string;
  userName: string;
  imap: ServerSettings | null;
  smtp: ServerSettings;
}

export interface ImportFolder {
  name: string;
  role: FolderRole | null;
  folder: string | null;
  total: number | null;
  copied: number;
  skipped: number;
  isDone: boolean;
}

export type ImportState = 'pending' | 'running' | 'paused' | 'completed' | 'failed' | 'cancelled';

export interface MailImport {
  id: string;
  source: ImportSource;
  name: string;
  state: ImportState;
  problem: string | null;
  nextTryAt: string | null;
  folders: ImportFolder[];
  totalMessages: number | null;
  copiedMessages: number;
  skippedMessages: number;
  notCopied: { leftOut: number; tooLarge: number; unreadable: number };
  createdAt: string;
  finishedAt: string | null;
  upload: { file: string; size: number; nextOffset: number } | null;
}

export interface ImapAccount {
  host: string;
  port?: number;
  security?: 'tls' | 'starttls';
  userName: string;
  password: string;
}

export type SendingMode = 'never' | 'with_approval' | 'direct';
export type RecipientRule = 'known_contacts' | 'list' | 'anyone';

export interface Grant {
  name: string;
  mailboxIds: string[];
  canDraft: boolean;
  canOrganize: boolean;
  sending: SendingMode;
  recipients: RecipientRule;
  allowedRecipients: string[];
  dailySendLimit: number;
}

export interface AgentClient {
  id: string;
  name: string;
  host: string | null;
  isVerified: boolean;
}

export interface Agent extends Grant {
  id: string;
  sentToday: number;
  client: AgentClient | null;
  createdAt: string;
  lastUsedAt: string | null;
  key?: string;
}

export interface AgentActivityDetail {
  query?: string;
  found?: number;
  subject?: string;
  file?: string;
  to?: string[];
  more?: number;
  messages?: number;
  move_to?: string;
  result?: 'draft_saved' | 'sent' | 'declined' | 'waiting_for_approval';
  reason?: string;
}

export interface AgentActivity {
  id: string;
  agentId: string;
  mailboxId: string | null;
  at: string;
  action: string;
  detail: AgentActivityDetail;
  refused: boolean;
}

export interface Approval {
  id: string;
  draftId: string;
  requestedAt: string;
  connection: { id: string; name: string } | null;
  draft: MessageSummary;
}

export interface ConsentQuestion {
  client: AgentClient;
  returnsTo: string;
  mailboxes: { id: string; address: string; displayName: string; permission: Permission }[];
}

export interface LinkRequest {
  code: string;
  name: string;
  askedFrom: string;
  createdAt: string;
  expiresAt: string;
  sharedDomain: string | null;
  ownDomains: string[];
}

export interface LinkedServer {
  id: string;
  name: string;
  domain: string;
  isShared: boolean;
  addresses: string[];
  waitingMessages: number;
  waitingBytes: number;
  sentToday: number;
  createdAt: string;
  lastConnectedAt: string;
}
