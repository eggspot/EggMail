export type Role = 'admin' | 'tenant' | 'member';

export interface Me {
  user: string;
  userId: string | null;
  role: Role;
  tenantId: string | null;
  tenantName?: string | null;
  csrfToken: string | null;
  mustChangePassword: boolean;
  mustSetUpSecondFactor?: boolean;
  hasPassword?: boolean;
}

export type ImportSource = 'imap' | 'microsoft' | 'file';

export interface Capabilities {
  version: string;
  limits: { maxMessageBytes: number; maxRecipients: number };
  externalSignIn: { provider: string; displayName: string } | null;
  mailImport: { sources: ImportSource[]; partBytes: number } | null;
  aiAccess: { url: string | null; allowsRegistration: boolean } | null;
  linkedServers: boolean;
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

export type FolderRole = 'inbox' | 'sent' | 'drafts' | 'archive' | 'spam' | 'trash' | 'snoozed' | 'scheduled';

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
  keywords: string[];
  isExternal: boolean;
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
  keywords: string[];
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
  receiptAskedBy: string | null;
  asksForReceipt: boolean;
  unsubscribe: Unsubscribe | null;
  hasInvitation: boolean;
}

export interface Unsubscribe {
  isOneClick: boolean;
  mailto: string | null;
  page: string | null;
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
  addLabelIds?: string[];
  removeLabelIds?: string[];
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
  label?: string;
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
  asksForReceipt?: boolean;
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
  ownDomains: string[];
}

export interface LinkedServer {
  id: string;
  name: string;
  domain: string;
  addresses: string[];
  waitingMessages: number;
  waitingBytes: number;
  sentToday: number;
  createdAt: string;
  lastConnectedAt: string;
}

export type LabelColor = 'gray' | 'red' | 'orange' | 'yellow' | 'green' | 'teal' | 'blue' | 'purple' | 'pink';

export interface Label {
  id: string;
  name: string;
  color: LabelColor;
  keyword: string;
}

export interface MailTimer {
  messageId: string;
  kind: 'snooze' | 'send';
  dueAt: string;
}

export interface Template {
  id: string;
  name: string;
  subject: string;
  html: string;
}

export type TextTest = 'contains' | 'contains_not' | 'is' | 'begins_with' | 'ends_with';

export type RuleCondition =
  | { look: 'from' | 'recipient' | 'subject' | 'body' | 'attachment_name'; test: TextTest; value: string }
  | { look: 'header'; name: string; test: TextTest; value: string }
  | { look: 'has_attachment' | 'is_external' | 'is_from_list'; value: boolean }
  | { look: 'larger_than'; bytes: number };

export type RuleAction =
  | { do: 'move_to'; folderId: string }
  | { do: 'label'; labelId: string }
  | { do: 'mark_read' | 'flag' | 'delete' | 'never_spam' }
  | { do: 'forward'; addresses: string[] };

export interface RuleBody {
  name: string;
  enabled: boolean;
  order: number;
  rule: { matches: 'all' | 'any'; conditions: RuleCondition[]; actions: RuleAction[]; stops: boolean };
}

export interface Rule extends RuleBody {
  id: string;
}

export interface AutoReply {
  isOn: boolean;
  startsAt: string | null;
  endsAt: string | null;
  subject: string;
  text: string;
  onlyCompany: boolean;
}

export interface Forwarding {
  addresses: string[];
  keepsCopy: boolean;
}

export interface SenderEntry {
  id: string;
  sender: string;
  isTrusted: boolean;
}

export interface HeldMail {
  id: string;
  receivedAt: string;
  from: string;
  to: string;
  subject: string | null;
  size: number;
  reason: 'virus' | 'dangerous_file' | 'company_rule' | 'moderation';
  heldFor: 'mailbox' | 'group';
}

export type FirstWeekday = 'monday' | 'sunday' | 'saturday';

export interface PersonPreferences {
  undoSeconds: number;
  notifies: 'inbox' | 'nothing';
  readReceipts: 'ask' | 'never';
  weekStartsOn: FirstWeekday;
}

export interface CompanyRules {
  name: string;
  forwarding: 'anywhere' | 'company' | 'nobody';
  allowsAppPasswords: boolean;
  peopleReleaseMail: boolean;
}

export interface ContactEntry {
  value: string;
  kind: string | null;
}

export interface CardBody {
  name: string;
  givenName: string | null;
  familyName: string | null;
  nickname: string | null;
  organization: string | null;
  title: string | null;
  emails: ContactEntry[];
  phones: ContactEntry[];
  addresses: ContactEntry[];
  birthday: string | null;
  url: string | null;
  note: string | null;
}

export interface Card extends CardBody {
  id: string;
  owner: string | null;
  mayChange: boolean;
}

export interface DirectoryEntry {
  name: string;
  address: string;
  isGroup: boolean;
}

export interface Calendar {
  id: string;
  name: string;
  color: LabelColor;
  isDefault: boolean;
  access: Access;
  owner: string | null;
  sharedWith: number;
}

export type Access = 'own' | 'write' | 'read';

export interface AddressBook {
  id: string;
  name: string;
  access: Access;
  owner: string | null;
  sharedWith: number;
}

export interface SharedPerson {
  userId: string;
  name: string;
  canWrite: boolean;
}

export type SharingChange = { userId: string; canWrite: boolean } | { address: string; canWrite: boolean };

export type InvitationReply = 'accepted' | 'tentative' | 'declined';
export type AttendeeAnswer = InvitationReply | 'waiting';

export interface CalendarEntry {
  eventId: string;
  calendarId: string;
  occurrence: string | null;
  summary: string | null;
  location: string | null;
  startsAt: string;
  endsAt: string;
  start: string;
  end: string;
  isAllDay: boolean;
  isFree: boolean;
  isCancelled: boolean;
  isRepeating: boolean;
  reminders: number[];
  hasAttendees: boolean;
  isOrganizer: boolean;
  myAnswer: AttendeeAnswer | null;
  isOwn: boolean;
  isPrivate: boolean;
  mayOpen: boolean;
}

export interface Attendee extends Contact {
  answer: AttendeeAnswer;
  isOptional: boolean;
  isMe: boolean;
}

export interface CalendarEvent {
  id?: string;
  calendarId?: string;
  occurrence: string | null;
  summary: string | null;
  description: string | null;
  location: string | null;
  url: string | null;
  start: string;
  end: string;
  timeZone: string | null;
  isAllDay: boolean;
  startsAt: string;
  endsAt: string;
  isFree: boolean;
  isPrivate: boolean;
  isCancelled: boolean;
  recurrence: string | null;
  isRepeating: boolean;
  reminders: number[];
  organizer: Attendee | null;
  attendees: Attendee[];
  isOrganizer: boolean;
  myAnswer: AttendeeAnswer | null;
  mayChange: boolean;
}

export interface EventBody {
  calendarId?: string;
  mailboxId?: string;
  summary: string;
  description?: string;
  location?: string;
  url?: string;
  start: string;
  end: string;
  timeZone?: string;
  isFree?: boolean;
  isPrivate?: boolean;
  recurrence?: string;
  reminders: number[];
  attendees: { address: string; name?: string; isOptional?: boolean }[];
  sendsInvitations?: boolean;
  language?: 'en' | 'vi';
}

export type EventScope = 'one' | 'following' | 'all';

export interface EventPart {
  occurrence?: string;
  scope?: EventScope;
}

export interface BusyPerson {
  address: string;
  isKnown: boolean;
  busy: { startsAt: string; endsAt: string }[];
}

export interface Invitation {
  method: string;
  event: CalendarEvent;
  eventId: string | null;
  myAnswer: AttendeeAnswer | null;
  canAnswer: boolean;
  isOutdated: boolean;
  conflicts: string[];
}
