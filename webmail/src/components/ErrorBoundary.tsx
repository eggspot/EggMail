import { Guard } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import type { Texts } from '../i18n';
import { Crash } from './Crash';

export function ErrorBoundary({ texts, children }: { texts: Texts; children: () => Child }) {
  const failed = (error: unknown) => {
    console.error(error);
    return <Crash texts={texts} />;
  };
  return <Guard failed={failed}>{children}</Guard>;
}
