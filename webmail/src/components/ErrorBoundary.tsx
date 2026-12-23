import { Component } from 'preact';
import type { ComponentChildren } from 'preact';
import type { Texts } from '../i18n';
import { Button } from './Button';
import { Placeholder } from './Placeholder';

export class ErrorBoundary extends Component<{ texts: Texts; children: ComponentChildren }, { hasFailed: boolean }> {
  override state = { hasFailed: false };

  static override getDerivedStateFromError() {
    return { hasFailed: true };
  }

  override componentDidCatch(error: unknown) {
    console.error(error);
  }

  override render() {
    if (!this.state.hasFailed) return this.props.children;
    const { crash } = this.props.texts;
    return (
      <Placeholder icon="alert" title={crash.title} text={crash.text}>
        <Button kind="primary" onClick={() => window.location.reload()}>
          {crash.reload}
        </Button>
      </Placeholder>
    );
  }
}
