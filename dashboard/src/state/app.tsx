import { batch, createContext, derived, effect, every, kept, onEnd, state, untracked } from 'eggmail-ui';
import type { Live } from 'eggmail-ui';
import { account } from '../../../web-shared/account';
import type { SecondStep } from '../../../web-shared/account';
import { api } from '../api/endpoints';
import { ApiError, setCsrfToken, setTenantId as setClientTenant, setUnauthorizedHandler } from '../api/client';
import { friendlyMessage } from '../api/errorMessages';
import type { Capabilities, HistoryMode, Me, Tenant } from '../api/types';
import { safeGet, safeSet } from '../lib/hooks';

export type AppStatus = 'loading' | 'anonymous' | 'authenticated' | 'offline';

export interface AppState {
  status: Live<AppStatus>;
  me: Live<Me | null>;
  capabilities: Live<Capabilities | null>;
  offlineError: Live<ApiError | null>;
  signInNotice: Live<string | null>;
  tenants: Live<Tenant[]>;
  tenantId: Live<string | null>;
  setTenantId: (id: string) => void;
  historyMode: Live<HistoryMode>;
  isAdmin: Live<boolean>;
  login: (user: string, password: string) => Promise<SecondStep | null>;
  enter: () => Promise<void>;
  logout: () => Promise<void>;
  retry: () => void;
  refreshCapabilities: () => Promise<void>;
  refreshMe: () => Promise<void>;
  refreshTenants: (select?: string) => Promise<void>;
}

export const AppContext = createContext<AppState>('The state of the dashboard');
export const useApp = AppContext.use;

const TENANT_KEY = 'eggmail.tenant';
const CAPABILITIES_REFRESH_MS = 60_000;

function isOffline(e: unknown): e is ApiError {
  return e instanceof ApiError && (e.status === 0 || e.code === 'not_ready' || e.status >= 500);
}

export function createAppState(): AppState {
  const status = state<AppStatus>('loading');
  const me = state<Me | null>(null);
  const capabilities = state<Capabilities | null>(null);
  const offlineError = state<ApiError | null>(null);
  const signInNotice = state<string | null>(null);
  const tenants = state<Tenant[]>([]);
  const tenantId = state<string | null>(null);
  const attempt = state(0);

  const applyTenant = (id: string | null) => {
    setClientTenant(id);
    safeSet('session', TENANT_KEY, id);
    tenantId.set(id);
  };

  const loadTenants = async (user: Me) => {
    if (user.role !== 'admin' || user.mustChangePassword || user.mustSetUpSecondFactor) {
      tenants.set([]);
      applyTenant(null);
      return;
    }
    const list = await api.tenants();
    const stored = safeGet('session', TENANT_KEY);
    const pick = list.find((tenant) => tenant.id === stored) ?? list[0];
    batch(() => {
      tenants.set(list);
      applyTenant(pick ? pick.id : null);
    });
  };

  const enter = (user: Me) =>
    batch(() => {
      me.set(user);
      offlineError.set(null);
      signInNotice.set(null);
      status.set('authenticated');
    });

  const leave = () =>
    batch(() => {
      me.set(null);
      status.set('anonymous');
    });

  const stayOffline = (error: ApiError) =>
    batch(() => {
      offlineError.set(error);
      status.set('offline');
    });

  const refreshCapabilities = async () => {
    try {
      const known = await api.capabilities();
      capabilities.update((before) => kept(before, known));
    } catch {
    }
  };

  const start = async (isCurrent: () => boolean) => {
    status.set('loading');
    try {
      const known = await api.capabilities();
      if (!isCurrent()) return;
      capabilities.set(known);
    } catch (error) {
      if (!isCurrent()) return;
      if (isOffline(error)) return stayOffline(error);
    }
    try {
      const user = await api.me();
      if (isCurrent()) await loadTenants(user);
      if (isCurrent()) enter(user);
    } catch (error) {
      if (!isCurrent()) return;
      if (isOffline(error)) return stayOffline(error);
      if (error instanceof ApiError && error.code === 'tenant_disabled') signInNotice.set(friendlyMessage(error));
      offlineError.set(null);
      leave();
    }
  };

  const enterSession = async () => {
    const who = await api.me();
    await loadTenants(who);
    enter(who);
    void refreshCapabilities();
  };

  setUnauthorizedHandler(() => {
    setCsrfToken(null);
    leave();
  });
  onEnd(() => setUnauthorizedHandler(null));

  effect(() => {
    attempt();
    let isCurrent = true;
    onEnd(() => {
      isCurrent = false;
    });
    void untracked(() => start(() => isCurrent));
  });
  every(CAPABILITIES_REFRESH_MS, () => void refreshCapabilities(), () => status() === 'authenticated');

  return {
    status,
    me,
    capabilities,
    offlineError,
    signInNotice,
    tenants,
    tenantId,
    setTenantId: applyTenant,
    historyMode: derived(() => capabilities()?.history.mode ?? 'full'),
    isAdmin: derived(() => me()?.role === 'admin'),
    retry: () => attempt.update((count) => count + 1),
    refreshCapabilities,
    async login(user, password) {
      const step = await account.signIn(user, password);
      if (!step) await enterSession();
      return step;
    },
    enter: enterSession,
    async logout() {
      try {
        await api.logout();
      } catch {
      }
      applyTenant(null);
      leave();
    },
    async refreshMe() {
      const user = await api.me();
      await loadTenants(user);
      me.set(user);
    },
    async refreshTenants(select) {
      const list = await api.tenants();
      const current = list.find((tenant) => tenant.id === (select ?? tenantId()));
      batch(() => {
        tenants.set(list);
        if (select && current) applyTenant(current.id);
        else if (!current && list[0]) applyTenant(list[0].id);
      });
    },
  };
}
