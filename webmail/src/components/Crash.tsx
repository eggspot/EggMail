import type { Texts } from '../i18n';
import { Button } from './Button';
import { Placeholder } from './Placeholder';

export function Crash({ texts }: { texts: Texts }) {
  const { crash } = texts;
  return (
    <Placeholder icon="alert" title={crash.title} text={crash.text}>
      <Button kind="primary" onClick={() => window.location.reload()}>
        {crash.reload}
      </Button>
    </Placeholder>
  );
}
