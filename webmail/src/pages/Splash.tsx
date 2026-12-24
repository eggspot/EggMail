import { useText } from '../i18n';

export function Splash() {
  const { loading } = useText();
  return <div class="loading-bar splash" role="progressbar" aria-label={loading} />;
}
