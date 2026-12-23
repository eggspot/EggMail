let made = 0;

export function unique(prefix = 'e2e') {
  made += 1;
  return `${prefix}${Date.now().toString(36)}${made.toString(36)}`;
}

export const REQUIRED_PURPOSES = ['dkim', 'return_path'];
const ADDRESS_OF_THE_SERVER = '10.0.0.1';
const NOT_A_KEY = `v=DKIM1; k=rsa; p=${'A'.repeat(380)}`;

export function publishDomainRecords(dns, domain, { except = [], only, wrongDkim = false } = {}) {
  const wanted = domain.records.filter(({ purpose }) => !except.includes(purpose) && (!only || only.includes(purpose)));
  for (const { type, purpose, host, value } of wanted) {
    if (type === 'CNAME') dns.setCname(host, value);
    else if (type === 'MX') dns.setMx(host, value.split(' ')[1], Number(value.split(' ')[0]));
    else if (type === 'PTR') {
      dns.setA(value, ADDRESS_OF_THE_SERVER);
      dns.setPtr(`${ADDRESS_OF_THE_SERVER.split('.').reverse().join('.')}.in-addr.arpa`, value);
    } else dns.setTxt(host, purpose === 'dkim' && wrongDkim ? NOT_A_KEY : value);
  }
}

export async function createVerifiedDomain(admin, stack, tenant, prefix = 'send') {
  const domain = await admin.ok('POST', '/api/v1/domains', { name: `${unique(prefix)}.mail.test` }, { tenantId: tenant.id });
  publishDomainRecords(stack.dns, domain, { only: REQUIRED_PURPOSES });
  const verified = await admin.ok('POST', `/api/v1/domains/${domain.id}/verify`, undefined, { tenantId: tenant.id });
  if (verified.status !== 'verified') throw new Error(`The domain is not verified: ${JSON.stringify(verified)}`);
  return verified;
}

export function createRecipientDomain(stack, prefix = 'rcpt') {
  const name = `${unique(prefix)}.recipients.test`;
  stack.dns.setMx(name, `mx.${name}`);
  stack.dns.setA(`mx.${name}`, '127.0.0.1');
  return name;
}

export async function sendViaApi(stack, key, message) {
  const response = await fetch(`${stack.baseURL}/api/v1/messages`, {
    method: 'POST',
    headers: { authorization: `Bearer ${key}`, 'content-type': 'application/json' },
    body: JSON.stringify(message),
  });
  return { status: response.status, body: await response.json() };
}
