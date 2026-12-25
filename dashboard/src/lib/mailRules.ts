import type { CompanyAction, CompanyMailRule, RuleCondition, TextTest } from '../api/companyTypes';

export const LOOKS: { value: RuleCondition['look']; label: string }[] = [
  { value: 'from', label: 'Sender' },
  { value: 'recipient', label: 'Recipient' },
  { value: 'subject', label: 'Subject' },
  { value: 'body', label: 'Text of the message' },
  { value: 'attachment_name', label: 'Name of an attachment' },
  { value: 'has_attachment', label: 'Has an attachment' },
  { value: 'is_external', label: 'Crosses the border of the company' },
  { value: 'is_from_list', label: 'Comes from a mailing list' },
  { value: 'larger_than', label: 'Is larger than' },
  { value: 'header', label: 'Header' },
];

export const TESTS: { value: TextTest; label: string }[] = [
  { value: 'contains', label: 'contains' },
  { value: 'contains_not', label: 'does not contain' },
  { value: 'is', label: 'is exactly' },
  { value: 'begins_with', label: 'begins with' },
  { value: 'ends_with', label: 'ends with' },
];

export const ACTION_NAMES: { value: CompanyAction['do']; label: string; onlyIncoming?: boolean }[] = [
  { value: 'refuse', label: 'Refuse it' },
  { value: 'hold', label: 'Put it into quarantine', onlyIncoming: true },
  { value: 'treat_as_spam', label: 'Put it into Spam', onlyIncoming: true },
  { value: 'add_text', label: 'Add a text' },
  { value: 'add_to_subject', label: 'Add a note to the subject' },
  { value: 'copy_to', label: 'Send a copy to' },
];

const MEBIBYTE = 1024 * 1024;

export function blankCondition(look: RuleCondition['look']): RuleCondition {
  switch (look) {
    case 'has_attachment':
    case 'is_external':
    case 'is_from_list':
      return { look, value: true };
    case 'larger_than':
      return { look, bytes: 10 * MEBIBYTE };
    case 'header':
      return { look, name: '', test: 'contains', value: '' };
    default:
      return { look, test: 'contains', value: '' };
  }
}

export function blankAction(kind: CompanyAction['do']): CompanyAction {
  switch (kind) {
    case 'refuse':
      return { do: kind, text: 'This company does not accept this kind of mail.' };
    case 'add_text':
      return { do: kind, atTop: false, text: '' };
    case 'add_to_subject':
      return { do: kind, text: '[External]' };
    case 'copy_to':
      return { do: kind, addresses: [] };
    default:
      return { do: kind };
  }
}

const labelOf = <T extends string>(choices: { value: T; label: string }[], value: T) =>
  choices.find((choice) => choice.value === value)?.label ?? value;

export function describeCondition(condition: RuleCondition): string {
  const look = labelOf(LOOKS, condition.look);
  switch (condition.look) {
    case 'has_attachment':
    case 'is_external':
    case 'is_from_list':
      return `${look}: ${condition.value ? 'yes' : 'no'}`;
    case 'larger_than':
      return `${look} ${(condition.bytes / MEBIBYTE).toFixed(1)} MiB`;
    case 'header':
      return `${look} ${condition.name} ${labelOf(TESTS, condition.test)} "${condition.value}"`;
    default:
      return `${look} ${labelOf(TESTS, condition.test)} "${condition.value}"`;
  }
}

export function describeAction(action: CompanyAction): string {
  const name = labelOf(ACTION_NAMES, action.do);
  if (action.do === 'copy_to') return `${name} ${action.addresses.join(', ')}`;
  if (action.do === 'add_text') return `${name} at the ${action.atTop ? 'top' : 'end'}`;
  return action.do === 'add_to_subject' ? `${name}: ${action.text}` : name;
}

export function describeRule({ conditions, actions, matches }: CompanyMailRule): string {
  const when = conditions.length ? conditions.map(describeCondition).join(matches === 'all' ? ' and ' : ' or ') : 'Every message';
  return `${when}: ${actions.map(describeAction).join(', ').toLowerCase()}`;
}
