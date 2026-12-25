import { derived, loaded } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { company } from '../api/company';
import { useApp } from '../state/app';
import { hasScope } from './scopes';

export interface Person {
  id: string;
  userName: string;
}

export function loadedPeople(): { people: Live<Person[]>; error: Live<unknown>; canSeeEverybody: boolean } {
  const { me, isAdmin, tenantId } = useApp();
  const canSeeEverybody = isAdmin() || hasScope(me(), 'people');
  const found = loaded(async (): Promise<Person[]> => {
    const [person, tenant] = [me(), tenantId()];
    if (isAdmin() ? tenant : canSeeEverybody) return company.people();
    return person ? [{ id: person.userId, userName: person.user }] : [];
  });
  return { people: derived(() => found.data() ?? []), error: found.error, canSeeEverybody };
}
