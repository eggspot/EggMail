import { api } from '../api/endpoints';
import { useApp } from '../state/app';
import { useApi } from './hooks';

export interface Person {
  id: string;
  userName: string;
}

export function usePeople(): { people: Person[]; error: unknown; canSeeEverybody: boolean } {
  const { me, isAdmin, tenantId } = useApp();
  const found = useApi<Person[]>(async () => (isAdmin && tenantId ? api.usersOfTenant(tenantId) : me ? [{ id: me.userId, userName: me.user }] : []), [isAdmin, tenantId]);
  return { people: found.data ?? [], error: found.error, canSeeEverybody: isAdmin };
}
