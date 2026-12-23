import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const repositoryRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..', '..');
const PROGRAM = process.platform === 'win32' ? 'mta.exe' : 'mta';
const LONGEST_BUILD_REPORT_BYTES = 256 * 1024 * 1024;
const PAGES = { dashboard: 'wwwroot', webmail: path.join('wwwroot', 'mail') };

function buildServer() {
  const built = spawnSync('cargo', ['build', '--release', '--locked', '--package', 'eggmail-server', '--bin', 'mta', '--message-format=json'], {
    cwd: repositoryRoot,
    encoding: 'utf8',
    maxBuffer: LONGEST_BUILD_REPORT_BYTES,
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  if (built.status !== 0) throw new Error('The server does not build: run `cargo build --release -p eggmail-server` to see why.');
  const reports = built.stdout.split('\n').filter((line) => line.startsWith('{')).map((line) => JSON.parse(line));
  const program = reports.find((report) => report.reason === 'compiler-artifact' && report.target.name === 'mta' && report.executable);
  if (!program) throw new Error('cargo did not say where it put the server.');
  return program.executable;
}

function copyPages(directory, tested) {
  for (const [name, place] of Object.entries(PAGES)) {
    const pages = path.join(repositoryRoot, name, 'dist');
    if (fs.existsSync(path.join(pages, 'index.html'))) fs.cpSync(pages, path.join(directory, place), { recursive: true });
    else if (name === tested) throw new Error(`${name}/dist is missing: run \`npm run build\` in ${name} first.`);
  }
}

export function programOfTheServer() {
  const directory = process.env.EGGMAIL_E2E_APP_DIR;
  if (!directory) throw new Error('EGGMAIL_E2E_APP_DIR is not set: the global setup of Playwright prepares the server.');
  return path.join(directory, PROGRAM);
}

export function prepareServer(tested) {
  const built = process.env.EGGMAIL_E2E_BINARY || buildServer();
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), 'eggmail-e2e-app-'));
  fs.copyFileSync(built, path.join(directory, PROGRAM));
  copyPages(directory, tested);
  process.env.EGGMAIL_E2E_APP_DIR = directory;
  return () => fs.rmSync(directory, { recursive: true, force: true, maxRetries: 10 });
}
