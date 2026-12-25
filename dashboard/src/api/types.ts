
export type Role = 'admin' | 'tenant' | 'member';
export type HistoryMode = 'full' | 'statsonly';

export interface Me {
  user: string;
  userId: string;
  role: Role;
  tenantId: string | null;
  tenantName?: string | null;
  csrfToken?: string;
  mustChangePassword?: boolean;
  mustSetUpSecondFactor?: boolean;
  hasPassword?: boolean;
  scopes?: string[] | null;
}

export interface CapabilityWarning {
  code: string;
  message: string;
}

export interface Capabilities {
  version: string;
  backend: string;
  history: { mode: HistoryMode };
  content: { retentionDays: number; storeAttachments: boolean };
  limits: { maxMessageBytes: number; maxRecipients: number };
  inbound: { enabled: boolean };
  externalSignIn?: { provider: string; displayName: string } | null;
  linkedServers?: boolean;
  warnings: CapabilityWarning[];
}

export type { FieldError, Problem } from '../../../web-shared/problem';

export interface Page<T> {
  items: T[];
  next_cursor?: string | null;
}


export type MessageStatus =
  | 'queued'
  | 'delivered'
  | 'deferred'
  | 'bounced'
  | 'expired'
  | 'suppressed'
  | 'cancelled'
  | 'complained'
  | string;

export interface MessageSummary {
  id: string;
  receivedAt: string;
  subject: string;
  from: string;
  recipients: string[];
  recipientCount?: number;
  status: MessageStatus;
  size: number;
  tags?: string[];
}

export interface AttachmentInfo {
  filename: string;
  content_type?: string;
  contentType?: string;
  size?: number;
  content_id?: string | null;
}

export interface MessageDetail extends MessageSummary {
  tenantId: string;
  content: {
    state: 'available' | 'body_expired' | 'not_recorded';
    text?: string;
    html?: string;
    attachments: AttachmentInfo[];
    truncated?: boolean;
  };
  rawRetained: boolean;
}

export type DeliveryEventType =
  | 'queued'
  | 'delivered'
  | 'deferred'
  | 'bounced'
  | 'expired'
  | 'suppressed'
  | 'cancelled'
  | 'complained'
  | 'aborted_by_switch'
  | 'possible_duplicate'
  | string;

export interface TlsDetails {
  used?: boolean;
  version?: string;
  cipher?: string;
  verified?: boolean;
  policy?: string;
  peerSubject?: string;
  peerIssuer?: string;
  peerSha256?: string;
  [extra: string]: unknown;
}

export interface DeliveryEvent {
  id: string;
  type: DeliveryEventType;
  at: string;
  recipient?: string | null;
  smtpCode?: number | null;
  enhancedCode?: string | null;
  message?: string | null;
  mxHost?: string | null;
  route?: string | null;
  tls?: TlsDetails | null;
}

export interface MessageQuery {
  recipient?: string;
  sender?: string;
  subject?: string;
  status?: string;
  from?: string;
  to?: string;
  limit?: number;
  cursor?: string;
}

export interface SendMessageRequest {
  from: string;
  to: string[];
  cc?: string[];
  bcc?: string[];
  reply_to?: string;
  subject: string;
  text?: string;
  html?: string;
  headers?: Record<string, string>;
  attachments?: { filename: string; content_type: string; content: string; content_id?: string | null }[];
  store_attachments?: boolean;
  tags?: string[];
}

export interface SendMessageResponse {
  id: string;
  status: string;
  recipients: number;
}

export interface ResendResponse {
  id: string;
  recomposed?: boolean;
}

export interface CancelMessageResponse {
  id: string;
  status?: MessageStatus;
  cancelled: string[];
  inFlight: string[];
  transferHeld: string[];
  notWaiting: string[];
}


export type DomainStatus = 'pending' | 'verifying' | 'verified' | 'temporary_failure' | 'failed';
export type RecordPurpose = 'dkim' | 'dkim_ed25519' | 'return_path' | 'spf' | 'dmarc' | 'bounce_mx' | 'tls_rpt' | 'mta_sts' | 'mta_sts_host' | 'ptr' | 'inbound_mx' | 'imaps_srv' | 'submissions_srv' | 'autodiscover_srv' | 'caldavs_srv' | 'carddavs_srv';
export type RecordStatus = 'ok' | 'missing' | 'invalid' | 'mismatch' | 'pending';

export interface DnsRecord {
  type: string;
  host: string;
  value: string;
  ttl: number;
  purpose: RecordPurpose;
  status: RecordStatus;
  found?: string | null;
  expected?: string;
  required: boolean;
  publishable: boolean;
  note?: string | null;
}

export interface DkimKeyInfo {
  selector: string;
  publicKey: string;
  active: boolean;
  createdAt: string;
  retiredAt?: string | null;
}

export interface Domain {
  id: string;
  name: string;
  status: DomainStatus;
  sendingPaused: boolean;
  lastCheckedAt?: string | null;
  nextCheckAt?: string | null;
  lastError?: string | null;
  readyToSend: boolean;
  records: DnsRecord[];
  dkim: DkimKeyInfo;
  dkimKeys?: DkimKeyInfo[];
}

export interface MtaStsPolicy {
  url: string;
  host: string;
  content: string;
}

export interface DomainRecords {
  id: string;
  name: string;
  readyToSend: boolean;
  checkedAt: string | null;
  records: DnsRecord[];
  zoneFile: string;
  mtaStsPolicy: MtaStsPolicy | null;
}


export interface Suppression {
  address: string;
  reason: string;
  createdAt?: string;
}


export interface Webhook {
  id: string;
  url: string;
  event_types: string[];
  enabled: boolean;
  disabledReason?: string | null;
  disabledAt?: string | null;
  createdAt?: string;
  secretRotationPending?: boolean;
  secret?: string;
}

export interface WebhookAttempt {
  id: string;
  outboxId: string;
  eventType?: string;
  at: string;
  status: number | null;
  durationMs: number;
  errorClass?: string | null;
  snippet?: string | null;
}


export interface ApiKey {
  id: string;
  name: string;
  prefix?: string;
  scopes: string[];
  createdAt: string;
  lastUsedAt?: string | null;
  key?: string;
}

export interface SmtpCredential {
  id: string;
  username: string;
  createdAt: string;
  password?: string;
}

export const API_KEY_SCOPES = ['send', 'read', 'domains', 'webhooks', 'suppressions', 'keys', 'inbound:read', 'inbound:write', 'mailboxes', 'people', 'protection', 'compliance'] as const;
export const ADMIN_KEY_SCOPES = ['tenants', 'users', 'usage', ...API_KEY_SCOPES] as const;


export interface StatsRow {
  period: string;
  sendingDomain?: string;
  recipientDomain?: string;
  accepted: number;
  delivered: number;
  deferred: number;
  hardBounce: number;
  softBounce: number;
  expired: number;
  complained: number;
  rejected: number;
  suppressed: number;
}

export interface StatsResponse {
  granularity?: 'hour' | 'day';
  rows: StatsRow[];
}

export interface StatsQuery {
  from?: string;
  to?: string;
  granularity?: 'hour' | 'day';
  domain?: string;
}

export interface RecentEvent {
  at: string;
  type: string;
  recipientDomain?: string;
  sendingDomain?: string;
  tenantId?: string;
  code?: string | null;
}


export interface SettingItem {
  key: string;
  value: string | number | boolean | null;
  type?: 'string' | 'number' | 'boolean' | 'enum';
  options?: string[];
  description?: string;
  locked?: boolean;
  requiresRestart?: boolean;
}

export interface SettingsResponse {
  items: SettingItem[];
}

export interface Tenant {
  id: string;
  name: string;
  status: 'active' | 'suspended' | string;
  externalId?: string | null;
  createdAt?: string;
  quotaBytes?: number | null;
}

export interface TenantPatch {
  name?: string;
  status?: 'active' | 'suspended';
  quotaBytes?: number | null;
}

export type MailboxPermission = 'read' | 'send' | 'manage';
export type MailboxStatus = 'active' | 'suspended' | 'deleted';

export interface MailboxMember {
  userId: string;
  userName: string;
  externalId?: string | null;
  permission: MailboxPermission;
}

export interface Mailbox {
  id: string;
  domainId: string;
  address: string;
  displayName: string;
  status: MailboxStatus;
  quotaBytes: number | null;
  dailySendLimit: number | null;
  externalId?: string | null;
  createdAt: string;
  deletedAt?: string | null;
  aliases?: string[];
  members?: MailboxMember[];
}

export interface MailboxQuery {
  domainId?: string;
  status?: MailboxStatus;
  limit?: number;
  cursor?: string;
}

export interface MailboxCreate {
  address: string;
  displayName?: string;
  quotaBytes?: number;
  members?: { userId: string; permission: MailboxPermission }[];
}

export interface MailboxPatch {
  displayName?: string | null;
  status?: 'active' | 'suspended';
  quotaBytes?: number | null;
  dailySendLimit?: number | null;
}

export interface UsageAmounts {
  mailboxCount: number;
  messageCount: number;
  mailboxBytes: number;
  inboundBytes: number;
  historyBytes: number;
  totalBytes: number;
}

export interface DomainUsage extends UsageAmounts {
  domainId: string | null;
  domain: string | null;
}

export interface TenantUsage extends UsageAmounts {
  quotaBytes: number | null;
  domains: DomainUsage[];
}

export interface MailboxUsage {
  mailboxId: string;
  domainId: string;
  address: string;
  status: MailboxStatus;
  quotaBytes: number;
  usedBytes: number;
  messageCount: number;
}

export interface DailyUsage extends UsageAmounts {
  day: string;
  tenantId: string;
}

export interface TenantUsageRow extends UsageAmounts {
  tenantId: string;
  name: string;
  quotaBytes: number | null;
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
  lastConnectedAt: string | null;
}

export interface ExternalLogin {
  provider: string;
  subject: string;
}

export interface DashboardUser {
  id: string;
  userName: string;
  role: Role;
  tenantId?: string | null;
  enabled: boolean;
  externalId?: string | null;
  createdAt: string;
  externalLogins?: ExternalLogin[];
  password?: string;
}

export interface CreateUserRequest {
  userName: string;
  role: Role;
  tenantId?: string;
  password?: string;
}

export interface CertificateInfo {
  id: string;
  subject: string;
  issuer?: string;
  san: string[];
  notBefore?: string;
  notAfter: string;
  source: 'acme' | 'upload' | 'self_signed' | string;
  active: boolean;
  thumbprint?: string;
}

export interface PressureIndicators {
  writerQueueDepth?: number;
  writerQueueOverThresholdSeconds?: number;
  commitP99Ms?: number;
  advisory: boolean;
  queueDepthThreshold?: number;
  queueThresholdSeconds?: number;
  commitP99ThresholdMs?: number;
  poolPendingRequests?: number;
  poolConnectionsInUse?: number;
  poolMaxSize?: number;
  poolWaitingPercent?: number;
  poolSamples?: number;
  poolTimeouts?: number;
  poolWindowSeconds?: number;
  poolWaitingPercentThreshold?: number;
}

export interface AcmeRenewal {
  certificateName: string;
  status: string;
  lastAttemptAt?: string | null;
  nextAttemptAt?: string | null;
  failures?: number;
  lastError?: string | null;
}

export interface MaintenanceState {
  running: boolean;
  startedAt?: string | null;
  finishedAt?: string | null;
  error?: string | null;
  reports: { job: string; durationMs: number; rowsAffected: number; detail?: string | null }[];
}

export interface AdminStatus {
  version: string;
  backend: string;
  historyMode: HistoryMode;
  uptimeSeconds?: number;
  queue: { depth: number; deferred: number; oldestDueAt?: string | null };
  storage: { healthy: boolean; detail?: string; warnings: CapabilityWarning[] };
  certificates: { subject: string; notAfter: string; source: string }[];
  pressure?: PressureIndicators;
  switch: { state: SwitchState };
}


export type SwitchState =
  | 'none'
  | 'draining'
  | 'quiescing'
  | 'fenced'
  | 'exporting'
  | 'importing'
  | 'verifying'
  | 'verified'
  | 'confirmed'
  | 'active'
  | 'finalized'
  | 'rolled_back'
  | 'failed';

export type SwitchTarget = 'postgres' | 'sqlite';
export type SwitchMode = 'drain' | 'quiesce';
export type SwitchInclude = 'queue' | 'history';

export interface SwitchTargetConfig {
  connectionName?: string;
  host?: string;
  port?: number;
  database?: string;
  path?: string;
}

export interface SwitchRequest {
  to: SwitchTarget;
  target: SwitchTargetConfig;
  include: SwitchInclude[];
  mode: SwitchMode;
}

export interface SwitchStartRequest extends SwitchRequest {
  exportPassphrase: string;
  confirmation: string;
}

export interface PreflightCheck {
  name: string;
  ok: boolean;
  message: string;
  severity?: 'info' | 'warning' | 'error';
}

export interface PreflightReport {
  ok: boolean;
  checks: PreflightCheck[];
  counts: { queuedMessages: number; historyRows: number; historyBytes: number; statsRows: number };
  estimate?: { seconds?: number; bytes?: number; unverified?: boolean };
  notCarried: string[];
  orchestratorManaged: boolean;
}

export interface VerifyTableCount {
  table: string;
  expected: number;
  actual: number;
}

export interface VerifyReport {
  ok: boolean;
  tables: VerifyTableCount[];
  checksumsOk: boolean;
  checkedAt?: string;
}

export interface SwitchStatus {
  switchId?: string;
  state: SwitchState;
  direction?: { from: string; to: string };
  mode?: SwitchMode;
  include?: SwitchInclude[];
  progress?: { phase: string; percent: number; rowsDone?: number; rowsTotal?: number };
  verifyReport?: VerifyReport;
  cutoverPatch?: { kind: string; text: string } | null;
  orchestratorManaged?: boolean;
  startedAt?: string;
  updatedAt?: string;
  error?: string | null;
}


export type RelayTlsMode = 'none' | 'starttls' | 'required' | 'verify' | 'implicit';

export interface RelayRoute {
  id: string;
  name: string;
  host: string;
  port: number;
  tlsMode: RelayTlsMode;
  userName: string | null;
  hasPassword: boolean;
  priority: number;
  enabled: boolean;
  domains: string[];
  sendingDomains: string[];
  warnings: string[];
}

export interface RelayRouteCreate {
  name: string;
  host: string;
  port?: number;
  tlsMode?: RelayTlsMode;
  userName?: string;
  password?: string;
  priority?: number;
  enabled?: boolean;
  domains: string[];
  sendingDomains?: string[];
}

export interface RelayRoutePatch {
  name?: string;
  host?: string;
  port?: number;
  tlsMode?: RelayTlsMode;
  userName?: string;
  password?: string;
  removeCredentials?: boolean;
  priority?: number;
  enabled?: boolean;
  domains?: string[];
  sendingDomains?: string[];
}

export type TlsPolicyLevel = 'none' | 'may' | 'encrypt' | 'verify';

export interface TlsPolicy {
  id: string;
  domainPattern: string;
  level: TlsPolicyLevel;
  warnings: string[];
}

export interface TlsPolicyCreate {
  domainPattern: string;
  level: TlsPolicyLevel;
  acknowledgeInsecure?: boolean;
}

export interface TlsPolicyPatch {
  domainPattern?: string;
  level?: TlsPolicyLevel;
  acknowledgeInsecure?: boolean;
}



export type InboundVerdictWord = 'none' | 'pass' | 'fail' | 'softfail' | 'neutral' | 'temperror' | 'permerror' | 'policy';
export type DmarcActionWord = 'record_only' | 'flag' | 'reject';
export type InboundActionKindWord = 'webhook' | 'forward' | 'store' | 'discard';
export type InboundActionStateWord = 'pending' | 'done' | 'failed';
export type InboundMatchKindWord = 'catch_all' | 'address' | 'wildcard';
export type InboundWebhookFormatWord = 'json' | 'raw_mime';

export interface InboundWarning {
  code: string;
  message: string;
}

export interface InboundEffective {
  maxMessageBytes: number;
  maxMessagesPerMinute: number;
  maxMessagesPerMinutePerRemote: number;
  maxStoredBytes: number;
  retentionDays: number;
}

export interface InboundSettings {
  domainId: string;
  enabled: boolean;
  dmarcAction: DmarcActionWord;
  maxMessageBytes: number | null;
  maxMessagesPerMinute: number | null;
  maxMessagesPerMinutePerRemote: number | null;
  maxStoredBytes: number | null;
  retentionDays: number | null;
  updatedAt: string | null;
  effective: InboundEffective;
  mx: { host: string | null; priority: number; status?: RecordStatus };
  warnings?: InboundWarning[];
}

export interface InboundSettingsPatch {
  enabled?: boolean;
  dmarcAction?: DmarcActionWord;
  maxMessageBytes?: number | null;
  maxMessagesPerMinute?: number | null;
  maxMessagesPerMinutePerRemote?: number | null;
  maxStoredBytes?: number | null;
  retentionDays?: number | null;
}

export interface InboundRouteMatch {
  kind: InboundMatchKindWord;
  localPart?: string | null;
  plusAddressing?: boolean;
}

export interface InboundRouteAction {
  kind: InboundActionKindWord;
  webhookEndpointId?: string | null;
  webhookFormat?: InboundWebhookFormatWord | null;
  forwardTo?: string[];
}

export interface InboundRoute {
  id: string;
  domainId: string;
  name: string;
  order: number;
  enabled: boolean;
  match: InboundRouteMatch;
  action: InboundRouteAction;
  createdAt: string;
  updatedAt: string;
  warnings?: InboundWarning[];
}

export interface InboundRouteInput {
  name?: string;
  order?: number;
  enabled?: boolean;
  match?: InboundRouteMatch;
  action?: InboundRouteAction;
}

export interface InboundRouteProbe {
  address: string;
  domainEnabled: boolean;
  route: InboundRoute | null;
  reply: string;
}

export interface InboundVerdict {
  result: InboundVerdictWord;
  domain?: string | null;
  policy?: string | null;
}

export interface InboundAuth {
  spf: InboundVerdict;
  spfHelo: InboundVerdict;
  dkim: InboundVerdict;
  dmarc: InboundVerdict;
  arc: InboundVerdict;
}

export interface InboundAction {
  kind: InboundActionKindWord;
  state: InboundActionStateWord;
  attempts: number;
  retryGeneration: number;
  nextAttemptAt: string | null;
  finishedAt: string | null;
  lastError: string | null;
  forwardMessageId: string | null;
  note?: string | null;
  currentKind?: InboundActionKindWord | null;
}

export interface InboundMessageSummary {
  id: string;
  domainId: string;
  domain: string;
  receivedAt: string;
  remoteIp: string;
  helo: string | null;
  tls: boolean;
  from: string;
  to: string;
  subject: string | null;
  size: number;
  auth: InboundAuth;
  dmarcFlagged: boolean;
  routeId: string | null;
  action: InboundAction;
  hasRaw: boolean;
}

export interface InboundAttachment {
  index: number;
  filename: string | null;
  content_type: string;
  size: number;
  content_id: string | null;
  disposition: string;
}

export interface InboundContent {
  state: 'available' | 'no_body';
  headers: { name: string; value: string }[];
  text?: string | null;
  html?: string | null;
  truncated: boolean;
  attachments: InboundAttachment[];
}

export interface InboundMessageDetail extends InboundMessageSummary {
  content: InboundContent;
}

export interface InboundMessageQuery {
  domainId?: string;
  recipient?: string;
  sender?: string;
  subject?: string;
  route?: string;
  action?: InboundActionKindWord;
  state?: InboundActionStateWord;
  dmarc?: InboundVerdictWord;
  dmarcFlagged?: boolean;
  from?: string;
  to?: string;
  limit?: number;
  cursor?: string;
}

export interface InboundUsage {
  messages: number;
  bodyBytes: number;
  pending: number;
  failed: number;
  oldestPendingAt: string | null;
}
