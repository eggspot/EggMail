import { useState } from 'preact/hooks';
import { api } from '../../api/endpoints';
import { ADMIN_KEY_SCOPES } from '../../api/types';
import { KeysCard } from '../../components/KeysCard';
import { Notice, OneTimeSecret, PageHeader } from '../../components/ui';
import { useDocumentTitle } from '../../lib/hooks';

const ADMIN_KEYS = { list: api.adminKeys, create: api.createAdminKey, revoke: api.revokeAdminKey };

export default function AdminKeys(_props: Record<string, unknown>) {
  useDocumentTitle('Admin keys');
  const [secret, setSecret] = useState<{ title: string; value: string; hint: string } | null>(null);
  return (
    <>
      <PageHeader title="Admin keys" subtitle="Keys for a platform of yours that creates tenants, people, domains and mailboxes here by itself." />
      {secret && <OneTimeSecret title={secret.title} secret={secret.value} hint={secret.hint} onDone={() => setSecret(null)} />}
      <Notice tone="warn">
        An admin key works for every tenant. The server accepts it only from the networks in <code>Api:AdminKeyAllowedNetworks</code>, by default this machine and private networks, and never through a proxy.
      </Notice>
      <KeysCard
        kind="Admin key"
        keys={ADMIN_KEYS}
        scopes={ADMIN_KEY_SCOPES}
        suggestedScopes={['tenants', 'users', 'domains', 'mailboxes']}
        placeholder="Shop platform"
        purpose="Create a key above when another system sets up tenants here."
        onSecret={(title, value, hint) => setSecret({ title, value, hint })}
      />
    </>
  );
}
