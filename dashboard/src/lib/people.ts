import { derived, loaded } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { api } from '../api/endpoints';
import { useApp } from '../state/app';

export interface Person {
  id: string;
  userName: string;
}

export function loadedPeople(): { people: Live<Person[]>; error: Live<unknown>; canSeeEverybody: boolean } {
  const { me, isAdmin, tenantId } = useApp();
  const found = loaded(async (): Promise<Person[]> => {
    const [person, tenant] = [me(), tenantId()];
    if (isAdmin() && tenant) return api.usersOfTenant(tenant);
    return person ? [{ id: person.userId, userName: person.user }] : [];
  });
  return { people: derived(() => found.data() ?? []), error: found.error, canSeeEverybody: isAdmin() };
}
