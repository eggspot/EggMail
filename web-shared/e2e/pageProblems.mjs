const PROVOKED_BY_TESTS = [
  /Failed to load resource: the server responded with a status of 4\d\d/,
  /Blocked script execution in '(?:about:srcdoc|http:\/\/127\.0\.0\.1:\d+\/mail\/frames\/[a-z-]+\.html)' because the document's frame is sandboxed/,
];

export async function watchForProblems(page) {
  const problems = [];
  page.on('pageerror', (error) => problems.push(`pageerror: ${error.message}`));
  page.on('console', (message) => {
    const isProblem = message.type() === 'error' || message.type() === 'warning';
    if (isProblem && !PROVOKED_BY_TESTS.some((known) => known.test(message.text()))) problems.push(`console.${message.type()}: ${message.text()}`);
  });
  await page.addInitScript(() => {
    window.__cspViolations = [];
    document.addEventListener('securitypolicyviolation', (event) => {
      window.__cspViolations.push(`${event.violatedDirective} blocked ${event.blockedURI || event.sample}`);
    });
  });
  return async (allowed = []) => {
    const violations = await page.evaluate(() => window.__cspViolations ?? []).catch(() => []);
    const found = [...problems, ...violations.map((violation) => `CSP violation: ${violation}`)];
    return found.filter((problem) => !allowed.some((expected) => expected.test(problem)));
  };
}

export async function attachServerLogOnFailure(testInfo, stack, name = 'server.log') {
  if (testInfo.status === testInfo.expectedStatus) return;
  await testInfo.attach(name, { body: stack.log().slice(-200_000), contentType: 'text/plain' });
}
