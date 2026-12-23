import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { startFakeDns } from './fakeDns.mjs';
import { ServerProcess, freePorts } from './serverProcess.mjs';
import { startSmtpSink } from './sinks.mjs';

export const NOTICE_BEGIN = '==================== EGGMAIL FIRST START: DASHBOARD ADMINISTRATOR ====================';
export const NOTICE_END = '==================== END OF THE ONE-TIME PASSWORD (it is never shown again) ====================';
const PORT_IS_TAKEN = /address already in use|EADDRINUSE|AddrInUse|only one usage of each socket address|use the same port/i;
const MOST_STARTS = 3;

function settingsOfTheTestMachine({ dataDirectory, ports, dns, sink }) {
  const listeners = ['submission', 'submissions', 'alternate', 'bounce'].flatMap((listener) => [
    [`Smtp__Listeners__${listener}__Port`, String(ports[listener])],
    [`Smtp__Listeners__${listener}__BindAddress`, '127.0.0.1'],
  ]);
  return {
    Sqlite__DataDirectory: dataDirectory,
    Dashboard__BindAddress: '127.0.0.1',
    Dashboard__HttpPort: String(ports.http),
    Dashboard__HttpsPort: String(ports.https),
    Dns__Servers__0: dns.endpoint,
    Delivery__RemotePort: String(sink.port),
    Delivery__AllowPrivateMxAddresses: 'true',
    Imap__Port: String(ports.imap),
    Imap__BindAddress: '127.0.0.1',
    ...Object.fromEntries(listeners),
  };
}

export async function startZeroConfigStack(options = {}) {
  for (let start = 1; ; start += 1) {
    try {
      return await startOnce(options);
    } catch (error) {
      if (start === MOST_STARTS || !PORT_IS_TAKEN.test(String(error?.message))) throw error;
    }
  }
}

async function startOnce({ variables = {}, name = 'zero' }) {
  const root = fs.mkdtempSync(path.join(os.tmpdir(), `eggmail-${name}-`));
  const missingDataDirectory = path.join(root, 'data');
  const [dns, sink] = await Promise.all([startFakeDns(), startSmtpSink()]);
  const [http, https, submission, submissions, alternate, bounce, challenge, imap] = await freePorts(8);
  const ports = { http, https, submission, submissions, alternate, bounce, challenge, imap };
  const baseURL = `http://127.0.0.1:${http}`;
  const underTest = Object.entries(variables).map(([key, value]) => [key, String(value).replaceAll('{challengePort}', String(challenge))]);
  const server = new ServerProcess({
    baseURL,
    logPath: path.join(root, 'server.log'),
    environment: {
      ...settingsOfTheTestMachine({ dataDirectory: missingDataDirectory, ports, dns, sink }),
      ...Object.fromEntries(underTest),
    },
  });
  const stop = async () => {
    await server.close();
    await Promise.all([dns.close(), sink.close()]);
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 10 });
  };
  try {
    await server.start();
  } catch (error) {
    await stop();
    throw error;
  }

  return {
    baseURL,
    httpsURL: `https://127.0.0.1:${https}`,
    ports,
    dataDirectory: missingDataDirectory,
    dns,
    sink,
    log: () => server.log(),
    logOfThisRun: () => server.logOfThisRun(),
    run: (command, environment) => server.run(command, environment),
    oneTimePassword() {
      const notices = server.log().split(NOTICE_BEGIN).slice(1).map((rest) => rest.split(NOTICE_END)[0]);
      if (notices.length > 1) throw new Error(`The notice with the one-time password is there ${notices.length} times.`);
      return /^\s*password:\s+(\S+)\s*$/m.exec(notices[0] ?? '')?.[1] ?? null;
    },
    async whileStopped(work) {
      await server.stop();
      try {
        await work();
      } finally {
        await server.start();
      }
    },
    restart: () => server.restart(),
    stop,
  };
}
