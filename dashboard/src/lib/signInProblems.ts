const PARAMETER = 'signInError';
const UNKNOWN = 'refused';
const PROBLEMS: Record<string, string> = {
  expired: 'The sign-in took too long or was started in another browser. Try again.',
  declined: 'The sign-in was cancelled.',
  refused: 'The other service did not accept the sign-in. Try again, or ask an administrator.',
  unavailable: 'The other service could not be reached. Try again in a moment.',
  too_many_attempts: 'Too many tries. Wait a few minutes and try again.',
  not_linked: 'Nobody here is linked to that account. An administrator can link it on the Users page.',
  disabled: 'This account is switched off. Ask an administrator.',
};

export function signInProblem(query: Record<string, string>): string | undefined {
  const problem = query[PARAMETER];
  return problem === undefined ? undefined : (PROBLEMS[problem] ?? PROBLEMS[UNKNOWN]);
}

export function withoutSignInProblem(url: string): string {
  const [path, query = ''] = url.split('?', 2);
  const kept = new URLSearchParams(query);
  kept.delete(PARAMETER);
  return kept.size ? `${path}?${kept}` : path;
}
