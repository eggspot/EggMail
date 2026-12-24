import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import net from 'node:net';
import os from 'node:os';
import { setTimeout as pause } from 'node:timers/promises';
import { programOfTheServer } from './serverApp.mjs';

const START_WITHIN_MS = 90_000;
const STOP_WITHIN_MS = 15_000;
const COMMAND_WITHIN_MS = 60_000;
const CONFIGURES_THE_SERVER = /^(EGGMAIL_|CLOUDFLARE_|MTA_|HOSTNAME$)|__/i;

export async function freePorts(count) {
  const servers = [];
  try {
    for (let i = 0; i < count; i += 1) {
      const server = net.createServer();
      await new Promise((resolve, reject) => {
        server.once('error', reject);
        server.listen(0, '127.0.0.1', resolve);
      });
      servers.push(server);
    }
    return servers.map((server) => server.address().port);
  } finally {
    await Promise.all(servers.map((server) => new Promise((resolve) => server.close(resolve))));
  }
}

function environmentWithoutSettings() {
  const kept = Object.entries(process.env).filter(([name]) => !CONFIGURES_THE_SERVER.test(name));
  return { ...Object.fromEntries(kept), HOSTNAME: os.hostname() };
}

export class ServerProcess {
  #child = null;
  #logFile;
  #runStartedAt = 0;

  constructor({ baseURL, logPath, settings = [], environment = {} }) {
    this.program = programOfTheServer();
    this.baseURL = baseURL;
    this.logPath = logPath;
    this.settings = settings;
    this.environment = { ...environmentWithoutSettings(), ...environment };
    this.#logFile = fs.openSync(logPath, 'a');
  }

  get isRunning() {
    return this.#child !== null && this.#child.exitCode === null && this.#child.signalCode === null;
  }

  log() {
    return fs.readFileSync(this.logPath, 'utf8');
  }

  logOfThisRun() {
    return fs.readFileSync(this.logPath).subarray(this.#runStartedAt).toString('utf8');
  }

  async start() {
    this.#runStartedAt = fs.statSync(this.logPath).size;
    this.#child = spawn(this.program, ['serve', ...this.settings], { env: this.environment, stdio: ['ignore', this.#logFile, this.#logFile] });
    const deadline = Date.now() + START_WITHIN_MS;
    while (!(await this.#isReady())) {
      if (!this.isRunning) throw new Error(`The server ended while it started:\n${this.logOfThisRun()}`);
      if (Date.now() > deadline) throw new Error(`The server did not become ready:\n${this.logOfThisRun()}`);
      await pause(200);
    }
  }

  async stop() {
    if (!this.isRunning) return;
    const child = this.#child;
    const ended = new Promise((resolve) => child.once('exit', resolve));
    child.kill('SIGTERM');
    const giveUp = setTimeout(() => child.kill('SIGKILL'), STOP_WITHIN_MS);
    await ended;
    clearTimeout(giveUp);
  }

  async restart() {
    await this.stop();
    await this.start();
  }

  run(command, environment = {}) {
    return this.runAsAnyone([...command, ...this.settings], environment);
  }

  runAsAnyone(command, environment = {}) {
    const ended = spawnSync(this.program, command, {
      encoding: 'utf8',
      env: { ...this.environment, ...environment },
      timeout: COMMAND_WITHIN_MS,
    });
    return { status: ended.status, output: `${ended.stdout ?? ''}${ended.stderr ?? ''}` };
  }

  runOrThrow(command, environment) {
    const { status, output } = this.run(command, environment);
    if (status !== 0) throw new Error(`mta ${command.join(' ')} ended with ${status}:\n${output}`);
    return output;
  }

  async close() {
    await this.stop();
    fs.closeSync(this.#logFile);
  }

  async #isReady() {
    try {
      return (await fetch(`${this.baseURL}/readyz`)).ok;
    } catch {
      return false;
    }
  }
}
