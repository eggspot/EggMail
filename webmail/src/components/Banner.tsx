import type { ComponentChildren } from 'preact';
import { useText } from '../i18n';
import { problemText } from '../lib/errors';
import { LinkButton } from './Button';
import { Icon } from './Icon';
import type { IconName } from './Icon';

type Kind = 'info' | 'warn' | 'bad' | 'ok' | 'ai';

const ICONS: Record<Kind, IconName> = { info: 'info', warn: 'alert', bad: 'alert', ok: 'check', ai: 'spark' };

interface BannerProps {
  kind: Kind;
  icon?: IconName;
  title?: ComponentChildren;
  actions?: ComponentChildren;
  class?: string;
  children?: ComponentChildren;
}

export function Banner({ kind, icon, title, actions, class: extra, children }: BannerProps) {
  return (
    <div class={['banner', `banner-${kind}`, extra].filter(Boolean).join(' ')} role={kind === 'bad' ? 'alert' : 'status'}>
      <Icon name={icon ?? ICONS[kind]} />
      <div class="banner-body">
        {title && <div class="banner-title">{title}</div>}
        {children && <div>{children}</div>}
        {actions && <div class="banner-actions">{actions}</div>}
      </div>
    </div>
  );
}

export function ProblemBanner({ error, onRetry, class: extra }: { error: unknown; onRetry?: () => void; class?: string }) {
  const texts = useText();
  if (error === undefined || error === null) return null;
  const retry = onRetry && <LinkButton onClick={onRetry}>{texts.tryAgain}</LinkButton>;
  return (
    <Banner kind="bad" class={extra} actions={retry}>
      {problemText(error, texts)}
    </Banner>
  );
}
