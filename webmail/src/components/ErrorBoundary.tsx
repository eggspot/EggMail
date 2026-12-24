import { Guard } from 'eggmail-ui';
import type { Child } from 'eggmail-ui';
import type { Texts } from '../i18n';
import { Button } from './Button';
import { Placeholder } from './Placeholder';

export function ErrorBoundary({ texts, children }: { texts: Texts; children: () => Child }) {
  const { crash } = texts;
  const failed = (error: unknown) => {
    console.error(error);
    return (
      <Placeholder icon="alert" title={crash.title} text={crash.text}>
        <Button kind="primary" onClick={() => window.location.reload()}>
          {crash.reload}
        </Button>
      </Placeholder>
    );
  };
  return <Guard failed={failed}>{children}</Guard>;
}
