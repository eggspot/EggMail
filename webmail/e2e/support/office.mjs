import { createRecipientDomain, createVerifiedDomain, unique } from '../../../web-shared/e2e/mailSetup.mjs';
import { deliver } from '../../../web-shared/e2e/smtpClient.mjs';
import { mimeMessage } from './mimeMessage.mjs';

export const PASSWORD = 'a-long-password-for-tests';
const STRANGER = 'david@sender.test';

export class Office {
  static async open(stack, admin) {
    const tenant = await admin.ok('POST', '/api/v1/admin/tenants', { name: unique('Office ') });
    const domain = await createVerifiedDomain(admin, stack, tenant, 'office');
    return new Office(stack, admin, tenant, domain);
  }

  constructor(stack, admin, tenant, domain) {
    this.stack = stack;
    this.admin = admin;
    this.tenant = tenant;
    this.domain = domain;
    this.recipientDomain = createRecipientDomain(stack);
  }

  addPerson({ role = 'member', password = PASSWORD } = {}) {
    const user = { userName: unique('person'), role, tenantId: this.tenant.id };
    return this.admin.ok('POST', '/api/v1/admin/users', password ? { ...user, password } : user);
  }

  addMailbox(name, displayName, members) {
    const mailbox = {
      address: `${name}@${this.domain.name}`,
      displayName,
      members: members.map(([person, permission]) => ({ userId: person.id, permission })),
    };
    return this.admin.ok('POST', '/api/v1/mailboxes', mailbox, { tenantId: this.tenant.id });
  }

  receive(mailbox, { from = `David Okafor <${STRANGER}>`, ...message }) {
    const data = mimeMessage({ from, to: mailbox.address, ...message });
    return deliver({ port: this.stack.ports.bounce, from: /[^<\s]+@[^>\s]+/.exec(from)[0], to: [mailbox.address], data });
  }

  received(subject) {
    return this.stack.sink.received.find(({ data }) => data.includes(`Subject: ${subject}`));
  }
}
