import { download, http, itemsOf } from './client';
import type {
  AuditEntry,
  AuditQuery,
  CompanyPerson,
  CompanyPolicy,
  DmarcRow,
  DmarcSummary,
  FoundMail,
  GroupBody,
  HeldMail,
  IdentityProviderBody,
  IdentityProviderInfo,
  LegalHold,
  MailGroup,
  MailRule,
  MailRuleBody,
  MailSearch,
  NewPerson,
  PersonPatch,
  SenderEntry,
  SendingAddress,
  SendingAddressBody,
} from './companyTypes';
import type { Page } from './types';

const enc = encodeURIComponent;
const all = async <T>(path: string) => itemsOf(await http.get<Page<T>>(path));
const searchText = (search: MailSearch) => {
  const wanted = Object.entries(search).filter(([, value]) => value);
  return new URLSearchParams(wanted as [string, string][]).toString();
};

export const company = {
  people: () => all<CompanyPerson>('/api/v1/people'),
  createPerson: (body: NewPerson) => http.post<CompanyPerson>('/api/v1/people', body),
  changePerson: (id: string, patch: PersonPatch) => http.patch<CompanyPerson>(`/api/v1/people/${enc(id)}`, patch),
  removePerson: (id: string) => http.del<void>(`/api/v1/people/${enc(id)}`),
  resetPassword: (id: string, password?: string) =>
    http.post<CompanyPerson>(`/api/v1/people/${enc(id)}/reset-password`, password ? { password } : {}),
  endSessions: (id: string) => http.del<void>(`/api/v1/people/${enc(id)}/sessions`),
  removeSecondFactors: (id: string) => http.del<void>(`/api/v1/people/${enc(id)}/second-factors`),

  groups: () => all<MailGroup>('/api/v1/groups'),
  createGroup: (body: GroupBody) => http.post<MailGroup>('/api/v1/groups', body),
  changeGroup: (id: string, body: GroupBody) => http.patch<MailGroup>(`/api/v1/groups/${enc(id)}`, body),
  removeGroup: (id: string) => http.del<void>(`/api/v1/groups/${enc(id)}`),

  policy: () => http.get<CompanyPolicy>('/api/v1/policy'),
  changePolicy: (patch: Partial<CompanyPolicy>) => http.patch<CompanyPolicy>('/api/v1/policy', patch),

  mailRules: () => all<MailRule>('/api/v1/mail-rules'),
  createMailRule: (body: MailRuleBody) => http.post<MailRule>('/api/v1/mail-rules', body),
  changeMailRule: (id: string, body: MailRuleBody) => http.put<MailRule>(`/api/v1/mail-rules/${enc(id)}`, body),
  removeMailRule: (id: string) => http.del<void>(`/api/v1/mail-rules/${enc(id)}`),

  senders: () => all<SenderEntry>('/api/v1/senders'),
  addSender: (sender: string, isTrusted: boolean) => http.post<SenderEntry>('/api/v1/senders', { sender, isTrusted }),
  removeSender: (id: string) => http.del<void>(`/api/v1/senders/${enc(id)}`),

  quarantine: (cursor?: string) => http.get<Page<HeldMail>>('/api/v1/quarantine', { cursor }),
  releaseHeld: (id: string) => http.post<void>(`/api/v1/quarantine/${enc(id)}/release`),
  discardHeld: (id: string) => http.del<void>(`/api/v1/quarantine/${enc(id)}`),
  downloadHeld: (id: string) => download(`/api/v1/quarantine/${enc(id)}/raw`),

  identityProvider: () => http.get<IdentityProviderInfo>('/api/v1/identity-provider'),
  setIdentityProvider: (body: IdentityProviderBody) => http.put<IdentityProviderInfo>('/api/v1/identity-provider', body),
  removeIdentityProvider: () => http.del<void>('/api/v1/identity-provider'),

  audit: (query: AuditQuery) => http.get<Page<AuditEntry>>('/api/v1/audit', { ...query }),
  downloadAudit: ({ cursor: _cursor, tenantId: _tenantId, ...query }: AuditQuery) =>
    download(`/api/v1/audit/export?${new URLSearchParams(Object.entries(query).filter(([, value]) => value) as [string, string][])}`),
  platformAudit: (query: AuditQuery) => http.get<Page<AuditEntry>>('/api/v1/admin/audit', { ...query }),

  holds: () => all<LegalHold>('/api/v1/holds'),
  addHold: (name: string, mailboxIds: string[]) => http.post<LegalHold>('/api/v1/holds', { name, mailboxIds }),
  releaseHold: (id: string) => http.del<void>(`/api/v1/holds/${enc(id)}`),
  findMail: (search: MailSearch) => http.get<Page<FoundMail>>('/api/v1/compliance/messages', { ...search }),
  downloadMail: (search: MailSearch) => download(`/api/v1/compliance/messages/export?${searchText({ ...search, cursor: undefined })}`),
  downloadMessage: (mailboxId: string, id: string) =>
    download(`/api/v1/compliance/messages/${enc(mailboxId)}/${enc(id)}/raw`),

  dmarcSummary: (domainId: string, days: number) =>
    http.get<DmarcSummary>(`/api/v1/domains/${enc(domainId)}/dmarc-reports`, { days }),
  dmarcRows: (domainId: string, reportId: string) =>
    all<DmarcRow>(`/api/v1/domains/${enc(domainId)}/dmarc-reports/${enc(reportId)}`),

  sendingAddresses: () => all<SendingAddress>('/api/v1/admin/sending-addresses'),
  createSendingAddress: (body: SendingAddressBody) => http.post<SendingAddress>('/api/v1/admin/sending-addresses', body),
  changeSendingAddress: (id: string, body: SendingAddressBody) =>
    http.put<SendingAddress>(`/api/v1/admin/sending-addresses/${enc(id)}`, body),
  removeSendingAddress: (id: string) => http.del<void>(`/api/v1/admin/sending-addresses/${enc(id)}`),
  chooseSendingAddress: (tenantId: string, sendingAddressId: string | null) =>
    http.put<{ sendingAddressId: string | null }>(`/api/v1/admin/tenants/${enc(tenantId)}/sending-address`, { sendingAddressId }),
};
