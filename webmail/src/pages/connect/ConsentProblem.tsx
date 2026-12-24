import { AuthPage } from '../../components/AuthPage';
import { Placeholder } from '../../components/Placeholder';
import { useText } from '../../i18n';
import { pageTitle } from '../../lib/hooks';
import { START_PATH } from '../../lib/places';

export function ConsentProblem({ reason }: { reason: string }) {
  const { ai, settings } = useText();
  const { consent } = ai;
  pageTitle(consent.problemTitle);
  return (
    <AuthPage>
      <Placeholder icon="alert" title={consent.problemTitle} text={consent.problems[reason] ?? consent.problems.invalid_request}>
        <a class="btn btn-secondary" href={START_PATH}>
          {settings.back}
        </a>
      </Placeholder>
    </AuthPage>
  );
}
