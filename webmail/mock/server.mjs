#!/usr/bin/env node
import { MockApp } from './app.mjs';

const { PORT = '8788', HOST = '127.0.0.1', MOCK_LATENCY_MS = '0' } = process.env;
const app = new MockApp({ latency: Number(MOCK_LATENCY_MS) });
const port = await app.listen(Number(PORT), HOST);
console.log(`Webmail mock on http://${HOST}:${port}/mail/ (sign in as lan, mai, new, first or admin with eggmail-demo)`);
