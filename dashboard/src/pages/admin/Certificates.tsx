import { action, derived, loaded, state } from 'eggmail-ui';
import type { Live, May } from 'eggmail-ui';
import { api } from '../../api/endpoints';
import { fieldErrors } from '../../api/errorMessages';
import type { AcmeRenewal, CertificateInfo } from '../../api/types';
import { CertificateExpiry } from '../../components/CertificateExpiry';
import {
  Button,
  Card,
  Chip,
  Dialog,
  DoneNote,
  EmptyState,
  Field,
  Listed,
  Notice,
  PageHeader,
  Problem,
  StatusChip,
  Table,
  Tabs,
  TextField,
  WhenLoaded,
  numeric,
} from '../../components/ui';
import { formatDateTime, formatRelative } from '../../lib/format';
import { pageTitle } from '../../lib/hooks';

const PEM_CERT = /-----BEGIN CERTIFICATE-----[\s\S]+-----END CERTIFICATE-----/;
const PEM_KEY = /-----BEGIN (?:RSA |EC )?PRIVATE KEY-----[\s\S]+-----END (?:RSA |EC )?PRIVATE KEY-----/;
const HOSTNAME = /^(?:[a-z0-9](?:[a-z0-9-]*[a-z0-9])?\.)+[a-z]{2,}$/i;

export function readAsBase64(file: Blob): Promise<string> {
  return new Promise((resolve, reject) => {
    const reader = new FileReader();
    reader.onerror = () => reject(reader.error ?? new Error('Could not read the file.'));
    reader.onload = () => {
      const bytes = new Uint8Array(reader.result as ArrayBuffer);
      let binary = '';
      for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
      resolve(btoa(binary));
    };
    reader.readAsArrayBuffer(file);
  });
}

function sourceChip(source: string) {
  if (source === 'self_signed') return <Chip tone="warn">self-signed</Chip>;
  if (source === 'acme') return <Chip tone="info">ACME</Chip>;
  if (source === 'upload') return <Chip tone="neutral">uploaded</Chip>;
  return <Chip>{source}</Chip>;
}

interface PemFieldProps {
  label: string;
  value: Live<string>;
  error: May<string | undefined>;
  hint: string;
  onInput: (text: string) => void;
}

function PemField({ label, value, error, hint, onInput }: PemFieldProps) {
  return (
    <Field label={label} error={error} hint={hint}>
      {({ id, describedBy, invalid }) => (
        <textarea
          id={id}
          value={value}
          spellcheck={false}
          autocomplete="off"
          aria-describedby={describedBy}
          aria-invalid={invalid}
          onInput={(e) => onInput(e.currentTarget.value)}
        />
      )}
    </Field>
  );
}

type Format = 'pem' | 'pfx';

interface CertificateFormProps {
  onDone: (message: string) => void;
  onCancel: () => void;
}

function UploadForm({ onDone, onCancel }: CertificateFormProps) {
  const format = state<Format>('pem');
  const certPem = state('');
  const keyPem = state('');
  const pfx = state<File | null>(null);
  const pfxPassword = state('');
  const local = state<Record<string, string>>({});

  const problems = (): Record<string, string> => {
    if (format() === 'pfx') return pfx() ? {} : { pfxBase64: 'Choose a PFX or PKCS#12 file.' };
    return {
      ...(PEM_CERT.test(certPem()) ? {} : { certificatePem: 'Paste a PEM certificate (-----BEGIN CERTIFICATE-----).' }),
      ...(PEM_KEY.test(keyPem()) ? {} : { privateKeyPem: 'Paste the PEM private key (-----BEGIN PRIVATE KEY-----).' }),
    };
  };
  const upload = action(async () => {
    local.set(problems());
    if (Object.keys(local()).length) return;
    const file = pfx();
    const body =
      format() === 'pfx' && file
        ? { pfxBase64: await readAsBase64(file), pfxPassword: pfxPassword() || undefined }
        : { certificatePem: certPem().trim(), privateKeyPem: keyPem().trim() };
    const cert = await api.uploadCertificate(body);
    for (const field of [certPem, keyPem, pfxPassword]) field.set('');
    pfx.set(null);
    onDone(`Uploaded ${cert.subject}. It is stored in the database with its private key encrypted.`);
  });
  const server = derived(() => fieldErrors(upload.error()));
  const errorOf = (field: string) => () => local()[field] ?? server()[field];
  const pemFields = () => (
    <>
      <PemField
        label="Certificate chain (PEM)"
        value={certPem}
        error={errorOf('certificatePem')}
        hint="The certificate first, then intermediates."
        onInput={certPem.set}
      />
      <PemField
        label="Private key (PEM)"
        value={keyPem}
        error={errorOf('privateKeyPem')}
        hint="Sent once over HTTPS, stored protected, and cleared from this page after the upload."
        onInput={keyPem.set}
      />
    </>
  );
  const pfxFields = () => (
    <>
      <Field label="PFX file" error={errorOf('pfxBase64')}>
        {({ id, describedBy, invalid }) => (
          <input
            id={id}
            type="file"
            accept=".pfx,.p12,application/x-pkcs12"
            aria-describedby={describedBy}
            aria-invalid={invalid}
            onChange={(e) => pfx.set(e.currentTarget.files?.[0] ?? null)}
          />
        )}
      </Field>
      <TextField
        label="PFX password (if any)"
        type="password"
        autocomplete="off"
        value={pfxPassword}
        onInput={pfxPassword.set}
        error={errorOf('pfxPassword')}
      />
    </>
  );

  return (
    <Dialog title="Upload a certificate" onClose={onCancel} isWide>
      <Tabs
        label="Certificate format"
        tabs={[
          { id: 'pem', label: 'PEM' },
          { id: 'pfx', label: 'PFX / PKCS#12' },
        ]}
        active={format}
        onChange={(id) => format.set(id as Format)}
      />
      <form
        class="stack"
        role="tabpanel"
        id={() => `panel-${format()}`}
        aria-labelledby={() => `tab-${format()}`}
        onSubmit={(e) => {
          e.preventDefault();
          void upload.run();
        }}
        noValidate
      >
        {() => (format() === 'pem' ? pemFields() : pfxFields())}
        <Problem of={() => (Object.keys(server()).length ? undefined : upload.error())} />
        <div class="row end">
          <Button onClick={onCancel}>Cancel</Button>
          <Button type="submit" variant="primary" busy={upload.isBusy}>
            Upload certificate
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

function AcmeForm({ onDone, onCancel }: CertificateFormProps) {
  const text = state('');
  const local = state('');
  const request = action(async () => {
    const domains = text().split(/[\s,;]+/).filter(Boolean);
    const bad = domains.find((d) => !HOSTNAME.test(d));
    if (!domains.length) return local.set('Enter at least one host name.');
    if (bad) return local.set(`"${bad}" is not a valid host name.`);
    local.set('');
    const made = await api.requestAcmeCertificate(domains);
    text.set('');
    onDone(made.message || `Certificate requested (${made.status}).`);
  });
  const refused = derived(() => fieldErrors(request.error()).domains);
  return (
    <Dialog title="Request a certificate (ACME)" onClose={onCancel} isWide>
      <form
        class="stack"
        onSubmit={(e) => {
          e.preventDefault();
          void request.run();
        }}
        noValidate
      >
        <TextField
          label="Host names"
          value={text}
          onInput={text.set}
          error={() => local() || refused()}
          hint="Separate several names with spaces or commas. Validation uses DNS-01 by default; no inbound port is needed."
          placeholder="mail.example.com"
        />
        <Problem of={() => (refused() ? undefined : request.error())} />
        <div class="row end">
          <Button onClick={onCancel}>Cancel</Button>
          <Button type="submit" variant="primary" busy={request.isBusy}>
            Request certificate
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

const RENEWAL_COLUMNS = ['Certificate', 'Status', 'Last attempt', 'Next attempt', numeric('Failures'), 'Last error'];

function RenewalRow({ r }: { r: AcmeRenewal }) {
  return (
    <tr>
      <th scope="row">{r.certificateName}</th>
      <td>
        <StatusChip status={r.status} />
      </td>
      <td>{r.lastAttemptAt ? `${formatDateTime(r.lastAttemptAt)} (${formatRelative(r.lastAttemptAt)})` : 'Never'}</td>
      <td>{r.nextAttemptAt ? formatDateTime(r.nextAttemptAt) : '-'}</td>
      <td class="num">{r.failures ?? 0}</td>
      <td class="wrap">{r.lastError ?? '-'}</td>
    </tr>
  );
}

function InstalledCertificates({ certs }: { certs: CertificateInfo[] }) {
  return (
    <>
      <Table caption="Installed certificates" columns={['Subject', 'Names', 'Issuer', 'Source', 'Not after', 'In use']}>
        {certs.map((c) => (
          <tr>
            <th scope="row">{c.subject}</th>
            <td class="wrap">{c.san.join(', ')}</td>
            <td class="wrap">{c.issuer ?? '-'}</td>
            <td>{sourceChip(c.source)}</td>
            <td>
              {formatDateTime(c.notAfter)} <CertificateExpiry notAfter={c.notAfter} />
            </td>
            <td>{c.active ? <span class="state state-ok">In use</span> : <span class="state state-off">Not in use</span>}</td>
          </tr>
        ))}
      </Table>
      {certs.some((c) => c.source === 'self_signed' && c.active) && (
        <Notice tone="warn">A self-signed certificate is in use. Mail clients and browsers will not trust it; upload or request a real certificate.</Notice>
      )}
    </>
  );
}

export default function Certificates() {
  pageTitle('Certificates');
  const list = loaded(() => api.certificates());
  const renewals = loaded(() => api.acmeRenewals());
  const message = state('');
  const adding = state<'none' | 'upload' | 'acme'>('none');
  const done = (text: string) => {
    adding.set('none');
    message.set(text);
    list.reload();
    renewals.reload();
  };
  const none = () => (
    <EmptyState icon="certificate" title="No certificates">Upload one, or request one with ACME. Until then the server uses a self-signed certificate.</EmptyState>
  );
  return (
    <>
      <PageHeader
        title="Certificates"
        subtitle="They encrypt mail on its way and this dashboard. A new one is used at once, without a restart."
        actions={
          <>
            <Button icon="upload" onClick={() => adding.set('upload')}>
              Upload
            </Button>
            <Button variant="primary" icon="plus" onClick={() => adding.set('acme')}>
              Request with ACME
            </Button>
          </>
        }
      />
      <DoneNote of={message} />
      <WhenLoaded of={list}>
        {(certs) => (
          <Card title="Installed certificates">
            <Listed items={certs} empty={none}>
              {() => () => <InstalledCertificates certs={certs()} />}
            </Listed>
          </Card>
        )}
      </WhenLoaded>
      <Card title="ACME renewals">
        <WhenLoaded of={renewals}>
          {(known) => (
            <Listed items={known} empty={() => <p class="muted">No certificate was requested through ACME yet.</p>}>
              {() => (
                <Table caption="ACME certificate renewals" columns={RENEWAL_COLUMNS}>
                  {() => known().map((r) => <RenewalRow r={r} />)}
                </Table>
              )}
            </Listed>
          )}
        </WhenLoaded>
      </Card>
      {() => {
        const Form = { upload: UploadForm, acme: AcmeForm, none: null }[adding()];
        return Form && <Form onDone={done} onCancel={() => adding.set('none')} />;
      }}
    </>
  );
}
