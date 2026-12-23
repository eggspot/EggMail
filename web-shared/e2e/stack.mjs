import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { ApiClient } from './apiClient.mjs';
import { startFakeDns } from './fakeDns.mjs';
import { ServerProcess, freePorts } from './serverProcess.mjs';
import { startSmtpSink, startWebhookReceiver } from './sinks.mjs';

export const ADMIN_USER = 'e2e-admin';
export const ADMIN_PASSWORD = 'e2e-correct-horse-battery-staple';
export const SERVER_HOST = 'mta.eggmail.test';
const STORAGE_SETTINGS = ['--Sqlite:DataDirectory=', '--Storage:'];

function settingsOf({ dataDirectory, ports, dns, sink, switchConnections, extraSettings }) {
  const listeners = ['submission', 'submissions', 'alternate', 'bounce'].flatMap((listener) => [
    `--Smtp:Listeners:${listener}:Port=${ports[listener]}`,
    `--Smtp:Listeners:${listener}:BindAddress=127.0.0.1`,
  ]);
  const targets = Object.entries(switchConnections).map(([name, connection]) => `--SwitchTarget:Connections:${name}=${connection}`);
  return [
    `--Sqlite:DataDirectory=${dataDirectory}`,
    `--Hostname=${SERVER_HOST}`,
    '--Dashboard:BindAddress=127.0.0.1',
    `--Dashboard:HttpPort=${ports.http}`,
    `--Dashboard:PublicUrl=http://127.0.0.1:${ports.http}`,
    '--Dashboard:HttpsEnabled=false',
    `--Dns:Servers:0=${dns.endpoint}`,
    '--Delivery:BounceDomain=bounces.eggmail.test',
    `--Delivery:RemotePort=${sink.port}`,
    '--Delivery:AllowPrivateMxAddresses=true',
    '--Webhooks:AllowHttp=true',
    '--Backup:Enabled=false',
    '--Observability:MetricsEndpointEnabled=false',
    '--Tls:ReportingEnabled=false',
    '--Inbound:Enabled=true',
    `--Imap:Port=${ports.imap}`,
    '--Imap:BindAddress=127.0.0.1',
    ...listeners,
    '--Smtp:Listeners:submissions:Enabled=false',
    '--Smtp:Listeners:alternate:Enabled=false',
    ...targets,
    ...extraSettings,
  ];
}

export async function startStack({ name = 'main', switchConnections = {}, extraSettings = [] } = {}) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), `eggmail-e2e-${name}-`));
  const dataDirectory = path.join(root, 'data');
  fs.mkdirSync(dataDirectory);
  const passwordFile = path.join(root, 'admin-password.txt');
  fs.writeFileSync(passwordFile, ADMIN_PASSWORD, { mode: 0o600 });

  const [dns, sink, webhooks] = await Promise.all([startFakeDns(), startSmtpSink(), startWebhookReceiver()]);
  const [http, submission, submissions, alternate, bounce, imap] = await freePorts(6);
  const ports = { http, submission, submissions, alternate, bounce, imap };
  const baseURL = `http://127.0.0.1:${http}`;
  const server = new ServerProcess({
    baseURL,
    logPath: path.join(root, 'server.log'),
    settings: settingsOf({ dataDirectory, ports, dns, sink, switchConnections, extraSettings }),
  });
  const stop = async () => {
    await server.close();
    await Promise.all([dns.close(), sink.close(), webhooks.close()]);
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 10 });
  };

  try {
    server.runOrThrow(['admin', 'create', '--user', ADMIN_USER, '--role', 'admin', '--password-file', passwordFile]);
    await server.start();
  } catch (error) {
    await stop();
    throw error;
  }

  return {
    baseURL,
    ports,
    root,
    dataDirectory,
    dns,
    sink,
    webhooks,
    log: () => server.log(),
    runAsAnyone: (command, environment) => server.runAsAnyone(command, environment),
    signedIn: (user = ADMIN_USER, password = ADMIN_PASSWORD) => new ApiClient(baseURL).signIn(user, password),
    async restart(...addedSettings) {
      server.settings.push(...addedSettings);
      await server.restart();
    },
    async restartWithStorage(...storageSettings) {
      const others = server.settings.filter((setting) => !STORAGE_SETTINGS.some((start) => setting.startsWith(start)));
      server.settings = [...others, ...storageSettings];
      await server.restart();
    },
    stop,
  };
}
