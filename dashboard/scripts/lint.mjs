#!/usr/bin/env node
import { resolve } from 'node:path';
import { lint } from '../../web-shared/scripts/lint.mjs';

lint(resolve(import.meta.dirname, '..'), { forbidsComments: true });
