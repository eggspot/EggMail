#!/usr/bin/env node
import { resolve } from 'node:path';
import { lint } from '../../web-shared/scripts/lint.mjs';

lint(resolve(import.meta.dirname, '..'), {
  forbidsComments: true,
  frameRights: ['allow-same-origin', 'allow-popups', 'allow-popups-to-escape-sandbox'],
  exceptions: {
    rawHtml: ['src/components/MessageFrame.tsx'],
    inlineStyle: ['src/lib/quote.ts'],
  },
});
