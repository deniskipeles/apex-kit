import { APEX_TOKEN } from '../constants';
import {
  Collection,
  CollectionRules,
  ConfigItem,
  FieldType,
  S3Config,
  SchemaField,
  AppRecord,
  SystemLog,
  AuthUser,
  StoredFile,
  InstantResult,
  Script,
  Template,
  AiAction,
  AppVersions,
  ApiKey,
  SiteFile,
  Tenant,
  UpgradeResponse,
  RollbackItem,
  DashboardData,
  AppDetails,
} from '../types';
import { ApexKit as PowerBase, ApexKitRealtimeWSClient as ApexKitRealtime } from './sdk';

// Initialize SDK
const apiUrl = import.meta.env.DEV
  ? import.meta.env.VITE_API_URL?.trim() || 'http://127.0.0.1:5000'
  : (typeof window !== 'undefined' ? window.origin : 'http://127.0.0.1:5000').trim();

const basePb = new PowerBase(apiUrl);

// Load persisted token
const storedToken = localStorage.getItem(APEX_TOKEN);
if (storedToken) {
  basePb.setToken(storedToken);
}

// --- DYNAMIC CLIENT PROXY ---
export const pb = new Proxy(basePb, {
  get(target, prop, receiver) {
    if (typeof window !== 'undefined') {
      const path = window.location.pathname;

      const tenantMatch =
        path.match(/\/(?:_dashboard\/)?tenant\/([^/]+)/) || path.match(/\/tenant\/([^/]+)/);
      if (tenantMatch && tenantMatch[1]) {
        const tenantInstance = target.tenant(tenantMatch[1]);
        return Reflect.get(tenantInstance, prop, receiver);
      }

      const sandboxMatch =
        path.match(/\/(?:_dashboard\/)?sandbox\/([^/]+)/) || path.match(/\/sandbox\/([^/]+)/);
      if (sandboxMatch && sandboxMatch[1]) {
        const sandboxInstance = target.sandbox(sandboxMatch[1]);
        return Reflect.get(sandboxInstance, prop, receiver);
      }
    }
    return Reflect.get(target, prop, receiver);
  },
});

export const realtime = new ApexKitRealtime(pb.baseUrl, pb.getToken());

const rawFetch = async (path: string) => {
  let baseUrl = apiUrl;
  if (typeof window !== 'undefined') {
    const pathName = window.location.pathname;
    const tenantMatch =
      pathName.match(/\/(?:_dashboard\/)?tenant\/([^/]+)/) || pathName.match(/\/tenant\/([^/]+)/);
    const sandboxMatch =
      pathName.match(/\/(?:_dashboard\/)?sandbox\/([^/]+)/) || pathName.match(/\/sandbox\/([^/]+)/);

    if (tenantMatch) baseUrl += `/tenant/${tenantMatch[1]}`;
    else if (sandboxMatch) baseUrl += `/sandbox/${sandboxMatch[1]}`;
  }

  const token = localStorage.getItem(APEX_TOKEN);
  const res = await fetch(`${baseUrl}/api/v1${path}`, {
    headers: { Authorization: `Bearer ${token}` },
  });

  if (!res.ok) {
    const txt = await res.text();
    throw new Error(txt || res.statusText);
  }
  return res;
};

const rawFetchWithBody = async (path: string, body: FormData) => {
  let baseUrl = apiUrl;
  if (typeof window !== 'undefined') {
    const pathName = window.location.pathname;
    const tenantMatch =
      pathName.match(/\/(?:_dashboard\/)?tenant\/([^/]+)/) || pathName.match(/\/tenant\/([^/]+)/);
    const sandboxMatch =
      pathName.match(/\/(?:_dashboard\/)?sandbox\/([^/]+)/) || pathName.match(/\/sandbox\/([^/]+)/);
    if (tenantMatch) baseUrl += `/tenant/${tenantMatch[1]}`;
    else if (sandboxMatch) baseUrl += `/sandbox/${sandboxMatch[1]}`;
  }

  const token = localStorage.getItem(APEX_TOKEN);
  const res = await fetch(`${baseUrl}/api/v1${path}`, {
    method: 'POST',
    headers: { Authorization: `Bearer ${token}` },
    body: body,
  });
  if (!res.ok) throw new Error(await res.text());
  return await res.json();
};

const downloadBlob = (blob: Blob, filename: string) => {
  const url = window.URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = filename;
  document.body.appendChild(a);
  a.click();
  a.remove();
  window.URL.revokeObjectURL(url);
};

// Wire shape of the collection payload, before it is flattened into SchemaField[].
interface SdkFieldDefinition {
  type?: string;
  required?: boolean;
  unique?: boolean;
  ose_indexed?: boolean;
  sql_indexed?: boolean;
  auto?: boolean;
  default?: unknown;
  uid?: string;
  position?: number;
  vectorize?: boolean;
  min?: number | null;
  max?: number | null;
  min_length?: number | null;
  max_length?: number | null;
  pattern?: string | null;
  options?: string[];
  mime_types?: string[];
  max_size?: number | null;
  dimension?: number | null;
  relation_to?: string;
  cascade_on_target_delete?: boolean;
}

interface SdkRelationDefinition {
  target_collection?: string;
  relation_type?: 'one' | 'many';
  required?: boolean;
  sql_indexed?: boolean;
  ose_indexed?: boolean;
  vectorize?: boolean;
  dimension?: number | null;
  position?: number;
  uid?: string;
  cascade_on_target_delete?: boolean;
}

interface SdkCollectionPayload {
  id: string | number;
  name: string;
  type?: Collection['type'];
  schema?: {
    fields?: Record<string, SdkFieldDefinition>;
    relations?: Record<string, SdkRelationDefinition>;
    policies?: CollectionRules;
    field_history?: Record<string, string[]>;
    composite_unique?: string[];
  };
}

const transformCollection = (payload: unknown): Collection => {
  const col = payload as SdkCollectionPayload;
  let schemaArray: SchemaField[] = [];

  if (col.schema && col.schema.fields) {
    schemaArray = Object.entries(col.schema.fields).map(([name, def]) => {
      let uiType = def.type;
      if (uiType === 'boolean') uiType = 'bool';

      return {
        name,
        type: uiType as FieldType,
        required: def.required ?? false,
        unique: def.unique,
        ose_indexed: def.ose_indexed,
        sql_indexed: def.sql_indexed,
        auto: def.auto,
        default: def.default,
        uid: def.uid,
        position: def.position,
        vectorize: def.vectorize,
        min: def.min,
        max: def.max,
        minLength: def.min_length,
        maxLength: def.max_length,
        pattern: def.pattern,
        options: def.options,
        mimeTypes: def.mime_types,
        maxSize: def.max_size,
        dimension: def.dimension,
        relationTo: def.relation_to,
        originalName: name,
      };
    });
  }

  if (col.schema && col.schema.relations) {
    Object.entries(col.schema.relations).forEach(([name, def]) => {
      schemaArray.push({
        name,
        type: 'relation',
        relationTo: def.target_collection,
        required: def.required || false,
        unique: def.relation_type === 'one' ? true : false,
        // --- ADD THESE PROPERTIES ---
        sql_indexed: def.sql_indexed || false,
        ose_indexed: def.ose_indexed || false,
        vectorize: def.vectorize || false,
        dimension: def.dimension || null,
        // ----------------------------
        originalName: name,
        position: def.position || 999,
        uid: def.uid || 'gen_rel',
        cascade_on_target_delete: def.cascade_on_target_delete || false,
      });
    });
  }

  schemaArray.sort((a, b) => (a.position || 0) - (b.position || 0));

  const rules = col.schema?.policies || {
    read: 'public',
    create: 'admin',
    update: 'admin',
    delete: 'admin',
  };
  const fieldHistory = col.schema?.field_history || {};
  // The SDK declares composite_unique as string[], but the API returns field groups.
  const compositeUnique = (col.schema?.composite_unique ?? []) as unknown as string[][];

  return {
    id: col.id.toString(),
    name: col.name,
    type: col.type || 'base',
    schema: schemaArray,
    rules: rules,
    fieldHistory: fieldHistory,
    compositeUnique: compositeUnique,
    created: new Date().toISOString(),
    updated: new Date().toISOString(),
  };
};

const readVisibility = (script: unknown): Script['visibility'] =>
  (script as { visibility?: string }).visibility === 'public' ? 'public' : 'private';

const isSearchableType = (type: string): boolean => {
  return ['string', 'text', 'email', 'url', 'select'].includes(type);
};

interface BackendSchemaPayload {
  fields: Record<string, SdkFieldDefinition>;
  relations: Record<string, SdkRelationDefinition>;
  policies: CollectionRules;
  field_history: Record<string, string[]>;
  composite_unique: string[][];
}

const transformToBackendSchema = (data: Partial<Collection>): BackendSchemaPayload => {
  const schema: BackendSchemaPayload = {
    fields: {},
    relations: {},
    policies: data.rules || {},
    field_history: data.fieldHistory || {},
    composite_unique: data.compositeUnique || [],
  };

  if (data.schema) {
    data.schema.forEach((field) => {
      const { name } = field;
      if (field.type === 'relation') {
        schema.relations[name] = {
          target_collection: field.relationTo,
          relation_type: field.unique ? 'one' : 'many',
          position: field.position,
          required: field.required,
          uid: field.uid,
          // --- ADD THESE PROPERTIES ---
          sql_indexed: field.sql_indexed || false,
          ose_indexed: field.ose_indexed || false,
          vectorize: field.vectorize || false,
          dimension: field.dimension || null,
          // ----------------------------
          cascade_on_target_delete: field.cascade_on_target_delete || false,
        };
        return;
      }
      const backendField: SdkFieldDefinition = {
        type: field.type,
        required: field.required,
        unique: field.unique,
        // Only allow ose_indexed to be true for searchable text fields. Force false for files, booleans, etc.
        ose_indexed: isSearchableType(field.type) ? field.ose_indexed || false : false,
        sql_indexed: field.sql_indexed || false,
        vectorize: field.vectorize || false,
        auto: field.auto !== undefined ? field.auto : false,
        default: field.default,
        uid: field.uid,
        position: field.position,
        min: field.min,
        max: field.max,
        min_length: field.minLength,
        max_length: field.maxLength,
        pattern: field.pattern,
        options: field.options,
        mime_types: field.mimeTypes,
        max_size: field.maxSize,
        dimension: field.dimension,
        relation_to: field.relationTo,
      };
      if (backendField.type === 'bool') {
        backendField.type = 'boolean';
      }
      Object.keys(backendField).forEach(
        (key) => backendField[key] === undefined && delete backendField[key]
      );
      schema.fields[name] = backendField;
    });
  }
  return schema;
};

export const apiClient = {
  getScope: () => pb.scope,
  setToken: (token: string) => basePb.setToken(token),
  apiUrl: apiUrl,
  logoUrl: apiUrl + '/logo?thumb=100x100',
  stripHtmlTags: (html: string) => {
    // Basic shim for stripping tags if util isn't exposed yet
    if (!html) return '';
    return html.replace(/<[^>]*>?/gm, '');
  },
  getAdminDashboardStats: async (): Promise<DashboardData> => pb.admins.getDashboardStats(),
  searchVector: (
    collectionId: string | number,
    field: string,
    vector: Array<number>,
    limit?: number
  ) => pb.collection(String(collectionId)).searchVectorWithVector(field, vector, { limit }),
  searchTextVector: (collectionId: string | number, queryText: string, limit?: number) =>
    pb.collection(String(collectionId)).searchVectorWithText(queryText, { limit }),
  reIndex: async (collectionId?: string) => {
    const res = await pb.admins.reIndex(collectionId);
    return res;
  },
  revectorizeCollection: async (collectionId: string | number, force?: boolean) => {
    const res = await pb.admins.revectorizeCollection(collectionId, force);
    return res;
  },
  flushVectors: async (modelToFlush: string) => {
    const res = await pb.admins.flushVectors(modelToFlush);
    return res;
  },

  system: {
    reload: async (target = null) => await pb.admins.reloadSystem(target),
    testEmail: async (email: string, templateType?: string) =>
      await pb.admins.testEmail(email, templateType),
    createBackup: async () => await pb.admins.createBackup(),
    listBackups: async () => await pb.admins.listBackups(),
    downloadBackup: async (filename: string) => {
      const blob = await pb.admins.downloadBackup(filename);
      downloadBlob(blob, filename);
    },
    restoreFromFile: async (filename: string) => await pb.admins.restoreFromFile(filename),
    restoreBackup: async (file: File) => await pb.admins.restoreBackup(file),
  },

  keys: {
    list: async (): Promise<ApiKey[]> => {
      const res = await pb.admins.listApiKeys();
      return res.map((k) => ({
        id: k.id.toString(),
        name: k.name,
        tenant_id: k.tenant_id || 'root',
        key_id: k.key_id || '',
        issuer: k.issuer || 'root',
        env_type: k.env_type || 'sys',
        roles: k.roles || [],
        status: k.status || 'active',
        bypass_cors: k.bypass_cors,
        created_at: k.created_at,

        // Legacy Fallbacks
        prefix: k.key_id || '',
        role: k.roles && k.roles.length > 0 ? k.roles[0] : 'user',
        scope: k.tenant_id === 'root' ? 'root' : `tenant:${k.tenant_id}`,
        created: k.created_at,
      }));
    },
    create: async (
      name: string,
      role = 'admin',
      scope = 'root',
      bypass_cors = true,
      env_type = 'sys',
      roles: string[] = ['admin'],
      target_tenant?: string
    ): Promise<{ key: string; info: ApiKey }> => {
      const res = await pb.admins.createApiKey(
        name,
        role,
        scope,
        bypass_cors,
        env_type,
        roles,
        target_tenant
      );
      return {
        key: res.key,
        info: {
          id: res.info.id.toString(),
          name: res.info.name,
          tenant_id: res.info.tenant_id || 'root',
          key_id: res.info.key_id || '',
          issuer: res.info.issuer || 'root',
          env_type: res.info.env_type || 'sys',
          roles: res.info.roles || [],
          status: res.info.status || 'active',
          bypass_cors: res.info.bypass_cors,
          created_at: res.info.created_at,

          // Legacy Fallbacks
          prefix: res.info.key_id || '',
          role: res.info.roles && res.info.roles.length > 0 ? res.info.roles[0] : 'user',
          scope: res.info.tenant_id === 'root' ? 'root' : `tenant:${res.info.tenant_id}`,
          created: res.info.created_at,
        },
      };
    },
    update: async (id: string, updates: Partial<ApiKey>) =>
      await pb.admins.updateApiKey(id, updates),
    delete: async (id: string) => await pb.admins.deleteApiKey(id),
  },

  root: {
    createTenant: (id: string) => basePb.admins.createTenant(id),
    deleteTenant: (id: string) => pb.admins.deleteTenant(id),
    updateTenant: (id: string, data: unknown) => pb.admins.updateTenant(id, data),
    listTenants: async (): Promise<Tenant[]> => {
      const res = await basePb.admins.listTenants();
      return (res || []).map((t) => ({
        id: t.id,
        name: t.name,
        status: t.status,
        tier: t.tier || 'free',
        stats: t.stats || {
          storage_mb: 0,
          max_storage_mb: 0,
          vector_count: 0,
          max_vectors: 0,
          ai_requests: 0,
          max_ai_requests: 0,
          max_sse: t.stats?.max_sse ?? 500,
          max_ws: t.stats?.max_ws ?? 300,
        },
        created_at: t.created_at,
      }));
    },
    updateStatus: async (id: string, status: 'active' | 'suspended' | 'archived') =>
      await pb.admins.updateTenantStatus(id, status),

    // [NEW] Scoped Sandbox Management (Parent Context)
    listSandboxes: async () => await pb.admins.listSandboxes(),
    createSandbox: (data: {
      name: string;
      clone_strategy: string;
      clone_record_limit?: number;
      model?: string;
      initial_prompt?: string;
      collections?: string[];
      scripts?: string[];
      templates?: string[];
    }) =>
      pb.admins.createSandbox(
        data.name,
        data.clone_strategy,
        data.clone_record_limit,
        data.model,
        data.initial_prompt,
        data.collections,
        data.scripts,
        data.templates
      ),
    deleteSandbox: async (id: string): Promise<void> => {
      let baseUrl = apiUrl;
      if (typeof window !== 'undefined') {
        const pathName = window.location.pathname;
        const tenantMatch = pathName.match(/^\/_dashboard\/tenant\/([^/]+)/);
        const sandboxMatch = pathName.match(/^\/_dashboard\/sandbox\/([^/]+)/);

        if (tenantMatch) baseUrl += `/tenant/${tenantMatch[1]}`;
        else if (sandboxMatch) baseUrl += `/sandbox/${sandboxMatch[1]}`;
      }

      const token = localStorage.getItem(APEX_TOKEN);
      const res = await fetch(`${baseUrl}/api/v1/admin/sandboxes/${id}`, {
        method: 'DELETE',
        headers: { Authorization: `Bearer ${token}` },
      });

      if (res.status !== 204) {
        const txt = await res.text();
        throw new Error(txt || 'Failed to delete sandbox');
      }
    },
    publishSandbox: async (id: string) => await pb.admins.publishSandbox(id),
    // wasm files management
    listWasm: async () => await pb.admins.listWasm(),
    uploadWasm: async (name: string, file: File) => await pb.admins.uploadWasm(name, file),
    fetchWasm: async (url: string, name?: string | undefined) =>
      await pb.admins.fetchWasm(url, name),
    deleteWasm: async (name: string) => await pb.admins.deleteWasm(name),

    // --- HOST BINARY UPGRADE & ROLLBACK METHODS ---
    listRollbacks: async (): Promise<RollbackItem[]> => {
      const res = await rawFetch('/admin/system/upgrade/rollbacks');
      return await res.json();
    },
    uploadUpgrade: async (file: File, sha256?: string): Promise<UpgradeResponse> => {
      const formData = new FormData();
      formData.append('file', file);
      if (sha256 && sha256.trim()) {
        formData.append('sha256', sha256.trim());
      }
      return await rawFetchWithBody('/admin/system/upgrade', formData);
    },
    remoteUpgrade: async (url: string, sha256?: string): Promise<UpgradeResponse> => {
      const baseUrl = apiUrl;
      const token = localStorage.getItem(APEX_TOKEN);
      const res = await fetch(`${baseUrl}/api/v1/admin/system/upgrade/remote`, {
        method: 'POST',
        headers: {
          'Content-Type': 'application/json',
          Authorization: `Bearer ${token}`,
        },
        body: JSON.stringify({ url, sha256: sha256?.trim() || undefined }),
      });
      if (!res.ok) {
        const txt = await res.text();
        throw new Error(txt || res.statusText);
      }
      return await res.json();
    },
    rollback: async (name: string): Promise<UpgradeResponse> => {
      const baseUrl = apiUrl;
      const token = localStorage.getItem(APEX_TOKEN);
      const res = await fetch(
        `${baseUrl}/api/v1/admin/system/upgrade/rollback/${encodeURIComponent(name)}`,
        {
          method: 'POST',
          headers: { Authorization: `Bearer ${token}` },
        }
      );
      if (!res.ok) {
        const txt = await res.text();
        throw new Error(txt || res.statusText);
      }
      return await res.json();
    },
    deleteRollback: async (name: string): Promise<void> => {
      const baseUrl = apiUrl;
      const token = localStorage.getItem(APEX_TOKEN);
      const res = await fetch(
        `${baseUrl}/api/v1/admin/system/upgrade/rollbacks/${encodeURIComponent(name)}`,
        {
          method: 'DELETE',
          headers: { Authorization: `Bearer ${token}` },
        }
      );
      if (!res.ok) {
        const txt = await res.text();
        throw new Error(txt || res.statusText);
      }
    },
  },

  auth: {
    listRoles: async () => await pb.auth.listRoles(),
    getMe: async () => {
      const u = await pb.auth.getMe();
      return {
        id: u.id.toString(),
        email: u.email,
        role: u.role,
        lastActive: new Date().toISOString(),
        scope: u.scope,
      };
    },
    login: async (email: string, password: string) => {
      const response = await pb.auth.login(email, password);
      localStorage.setItem(APEX_TOKEN, response.token);
      const user = {
        id: response.user.id.toString(),
        email: response.user.email,
        role: response.user.role,
        scope: response.user.scope,
        metadata: response.user.metadata,
        lastActive: new Date().toISOString(),
      };
      return { token: response.token, user };
    },
    logout: async () => {
      pb.auth.logout();
      localStorage.removeItem(APEX_TOKEN);
      return true;
    },
    requestPasswordReset: async (email: string) => {
      return await pb.auth.requestPasswordReset(email);
    },
    confirmPasswordReset: async (token: string, newPassword: string) => {
      return await pb.auth.confirmPasswordReset(token, newPassword);
    },
  },

  users: {
    list: async (
      page = 1,
      perPage = 20,
      search = ''
    ): Promise<{ items: AuthUser[]; total: number }> => {
      try {
        const res = await pb.admins.listUsers({
          page,
          per_page: perPage,
          sort: '',
          filter: search,
        });
        const items = res.items.map((u) => ({
          id: u.id.toString(),
          email: u.email,
          role: u.role,
          metadata: u.metadata,
          lastActive: new Date().toISOString(),
        }));
        return { items, total: res.total };
      } catch (e) {
        console.error('Error fetching users', e);
        return { items: [], total: 0 };
      }
    },
    create: async (data: Partial<AuthUser>): Promise<AuthUser> => {
      const res = await pb.admins.registerUser(
        data.email!,
        data.password,
        data.role,
        data.metadata
      );
      return {
        id: res.user.id.toString(),
        email: res.user.email,
        role: res.user.role,
        metadata: res.user.metadata,
      };
    },
    update: async (id: string, data: Partial<AuthUser>): Promise<AuthUser> => {
      const { email, role, password, metadata } = data;
      const res = await pb.admins.updateUser(id, email, password, role, metadata);

      // FIX 2: Explicitly cast 'id' because backend 'User' type has 'id' as string in SDK but might be number from raw response
      const updatedUser: AuthUser = {
        id: res.id.toString(), // Ensure string
        email: res.email || '',
        metadata: res.metadata,
        role: res.role,
      };
      return updatedUser;
    },
    delete: async (id: string): Promise<void> => {
      await pb.admins.deleteUser(id);
    },
  },

  configs: {
    list: async (): Promise<ConfigItem[]> => await pb.admins.listConfigs(),
    set: async (key: string, value: string, encrypt: boolean = false) =>
      await pb.admins.setConfig(key, value, encrypt),
    delete: async (key: string) => await pb.admins.deleteConfig(key),
  },

  sites: {
    deploy: async (file: File) => await pb.sites.deploy(file),
    list: async (): Promise<SiteFile[]> => {
      try {
        return await pb.sites.listFiles();
      } catch (e) {
        console.error('Failed to list site files', e);
        return [];
      }
    },
    delete: async (path: string): Promise<void> => {
      return await pb.sites.delete(path);
    },
  },

  collections: {
    list: async (): Promise<Collection[]> => {
      const cols = await pb.admins.listCollections();
      return cols.map(transformCollection);
    },
    get: async (id: string): Promise<Collection | undefined> => {
      const col = await pb.admins.getCollection(id);
      return col ? transformCollection(col) : undefined;
    },
    create: async (data: Partial<Collection>): Promise<Collection> => {
      const backendSchema = transformToBackendSchema(data);
      if (data.rules) backendSchema.policies = data.rules;
      if (data.compositeUnique) backendSchema.composite_unique = data.compositeUnique;
      if (data.fieldHistory) backendSchema.field_history = data.fieldHistory;

      const res = await pb.admins.createCollection(data.name as string, backendSchema);
      return transformCollection(res);
    },
    update: async (id: string, data: Partial<Collection>): Promise<Collection> => {
      const payload: {
        name?: string;
        schema?: BackendSchemaPayload;
        policies?: CollectionRules;
        composite_unique?: string[][];
        field_history?: Record<string, string[]>;
      } = { name: data.name };
      if (data.schema || data.rules) {
        payload.schema = transformToBackendSchema(data);
      }
      if (data.rules) payload.policies = data.rules;
      if (data.compositeUnique) payload.composite_unique = data.compositeUnique;
      if (data.fieldHistory) payload.field_history = data.fieldHistory;

      const res = await pb.admins.updateCollection(id, payload);
      return transformCollection(res);
    },
    delete: async (id: string): Promise<void> => pb.admins.deleteCollection(id),
    revectorize: (id: string | number, force?: boolean) =>
      pb.admins.revectorizeCollection(id, force),
    reIndex: (id: string) => pb.admins.reIndex(id),

    exportSchema: async () => {
      const res = await rawFetch('/admin/export-schema');
      const blob = await res.blob();
      const disposition = res.headers.get('Content-Disposition');
      let filename = 'apexkit-schema.json';
      if (disposition && disposition.indexOf('filename=') !== -1) {
        const matches = /filename[^;=\n]*=((['"]).*?\2|[^;\n]*)/.exec(disposition);
        if (matches != null && matches[1]) {
          filename = matches[1].replace(/['"]/g, '');
        }
      }
      downloadBlob(blob, filename);
    },
    importSchema: async (file: File, strategy: 'skip' | 'overwrite' | 'error' = 'skip') => {
      return await pb.admins.importSchema(file, strategy);
    },
  },

  records: {
    list: async (
      collectionId: string,
      page = 1,
      perPage = 20,
      expand = '',
      filter = {},
      sort = '-id'
    ): Promise<{ items: AppRecord[]; totalItems: number }> => {
      const result = await pb.collection(String(collectionId)).list({
        page,
        per_page: perPage,
        expand: expand,
        filter: filter,
        sort: sort,
      });

      const formattedItems = result.items.map((item) => ({
        id: item.id.toString(),
        collectionId,
        collectionName: 'unknown',
        created: new Date(item.created).toISOString(),
        updated: new Date(item.updated).toISOString(),
        ...item.data,
        expand: item.expand || {},
      }));

      return {
        items: formattedItems,
        totalItems: result.total,
      };
    },
    instantSearch: async (
      collectionId: string | number,
      query: string
    ): Promise<InstantResult[]> => {
      if (!query) return [];
      try {
        return await pb.collection(String(collectionId)).searchRecordsInstantlyWithOSE(query);
      } catch (e) {
        console.error('Instant search failed', e);
        return [];
      }
    },
    recordsSearchOSE: async (
      collectionId: string | number,
      query: string,
      options?: Record<string, unknown>
    ): Promise<InstantResult[]> => {
      if (!query) return [];
      try {
        const result = await pb
          .collection(String(collectionId))
          .searchRecordsWithOSE(query, options);
        return result.items.map((item) => ({
          id: item.id.toString(),
          collectionId,
          collectionName: 'unknown',
          created: new Date(item.created).toISOString(),
          updated: new Date(item.updated).toISOString(),
          ...item.data,
          expand: item.expand || {},
        }));
      } catch (e) {
        console.error('OSE Records search failed', e);
        return [];
      }
    },
    // [RENAMED] Matches the new SDK dynamic query engine
    searchRecordsWithSQLQueryEngine: async (
      collectionId: string | number,
      query: Record<string, unknown>
    ): Promise<InstantResult[]> => {
      if (!query) return [];
      try {
        const result = await pb
          .collection(String(collectionId))
          .searchRecordsWithSQLQueryEngine(query);
        return result.map((item) => ({
          id: item.id.toString(),
          collectionId,
          collectionName: 'unknown',
          created: new Date(item.created).toISOString(),
          updated: new Date(item.updated).toISOString(),
          ...item.data,
          expand: item.expand || {},
        }));
      } catch (e) {
        console.error('SQL Query Engine search failed', e);
        return [];
      }
    },
    create: async (collectionId: string, data: Record<string, unknown>): Promise<AppRecord> => {
      const res = await pb.collection(String(collectionId)).create(data);
      return {
        id: res.id.toString(),
        collectionId,
        collectionName: '',
        created: new Date(res.created).toISOString(),
        updated: new Date(res.updated).toISOString(),
        ...res.data,
      };
    },
    update: async (
      collectionId: string,
      id: string,
      data: Record<string, unknown>
    ): Promise<AppRecord> => {
      const res = await pb.collection(String(collectionId)).update(id, data);
      return {
        id: res.id.toString(),
        collectionId,
        collectionName: '',
        created: new Date(res.created).toISOString(),
        updated: new Date(res.updated).toISOString(),
        ...res.data,
      };
    },
    getOne: async (collectionId: string, recordId: string, expand = ''): Promise<AppRecord> => {
      const res = await pb.collection(String(collectionId)).get(recordId, { expand: expand });
      return {
        id: res.id.toString(),
        collectionId,
        collectionName: '',
        created: new Date(res.created).toISOString(),
        updated: new Date(res.updated).toISOString(),
        ...res.data,
        expand: res.expand || {},
      };
    },
    delete: async (collectionId: string, recordId: string): Promise<void> => {
      return await pb.collection(String(collectionId)).delete(recordId);
    },
    searchVectorWithText: async (
      collectionId: string | number,
      query: string,
      options: Record<string, unknown> = { limit: 10 }
    ) => {
      return await pb.collection(String(collectionId)).searchVectorWithText(query, options);
    },
    searchVectorWithVector: async (
      collectionId: string,
      field: string,
      vector: number[],
      options: Record<string, unknown> = { limit: 10 }
    ) => {
      return await pb
        .collection(String(collectionId))
        .searchVectorWithVector(field, vector, options);
    },
    searchImageVectorWithImage: async (
      collectionId: string | number,
      imageData: string,
      limit = 10
    ) => {
      return await pb.collection(String(collectionId)).searchImageVectorWithImage(imageData, limit);
    },
    searchImageVectorWithText: async (
      collectionId: string | number,
      queryText: string,
      limit = 10
    ) => {
      return await pb.collection(String(collectionId)).searchImageVectorWithText(queryText, limit);
    },
    getVector: async (collectionId: string, recordId: number | string) => {
      return await pb.collection(String(collectionId)).getVector(recordId);
    },
    importData: async (collectionName: string, file: File) => {
      const res = await pb.admins.importData(collectionName, file);
      return res;
    },
    exportData: async (collectionId: string, format: 'json' | 'csv' = 'json') => {
      const res = await rawFetch(`/admin/export-data/${collectionId}?format=${format}`);
      const blob = await res.blob();
      const disposition = res.headers.get('Content-Disposition');
      let filename = `collection_${collectionId}.${format}`;
      if (disposition && disposition.indexOf('filename=') !== -1) {
        const matches = /filename[^;=\n]*=((['"]).*?\2|[^;\n]*)/.exec(disposition);
        if (matches != null && matches[1]) {
          filename = matches[1].replace(/['"]/g, '');
        }
      }
      downloadBlob(blob, filename);
    },
  },

  getAppDetails: async () => {
    const token = localStorage.getItem(APEX_TOKEN);
    const headers: Record<string, string> = {};
    if (token) {
      headers['Authorization'] = `Bearer ${token}`;
    }

    const res = await fetch(`${pb.baseUrl}/app-details`, { headers });
    if (!res.ok) {
      throw new Error(`Failed to fetch app details from ${pb.baseUrl}/app-details`);
    }
    return (await res.json()) as AppDetails;
  },

  testS3Connection: async (config: S3Config) => {
    const payload = {
      bucket: config.bucket,
      region: config.region,
      endpoint: config.endpoint,
      access_key: config.accessKey,
      secret_key: config.secretKey,
    };
    return await pb.admins.testS3StorageConnection(payload);
  },

  migrateStorage: async (source: string, destination: string) => {
    // FIX 3: Cast arguments to specific union type as required by SDK
    return await pb.admins.migrateStorage(source as 'local' | 's3', destination as 'local' | 's3');
  },

  files: {
    list: async (
      page = 1,
      perPage = 20,
      search = ''
    ): Promise<{ items: StoredFile[]; totalItems: number }> => {
      try {
        const res = await pb.files.list(page, perPage);
        const items = await Promise.all(
          res.items.map(async (f) => ({
            id: f.id.toString(),
            name: f.original_name,
            size: f.size,
            mimeType: f.mime_type,
            url: await pb.files.getFileUrl(f.filename),
            created: f.created_at,
            updated: f.created_at,
          }))
        );
        // The SDK has no server-side file search, so this filters the current page.
        const needle = search.trim().toLowerCase();
        const matches = needle ? items.filter((f) => f.name.toLowerCase().includes(needle)) : items;
        return { items: matches, totalItems: res.total || items.length };
      } catch (e) {
        console.error('File list error', e);
        return { items: [], totalItems: 0 };
      }
    },
    upload: async (file: File): Promise<StoredFile> => {
      const res = await pb.files.upload(file);
      return {
        id: res.id.toString(),
        name: res.filename,
        size: file.size,
        mimeType: file.type,
        url: res.url,
        created: new Date().toISOString(),
        updated: new Date().toISOString(),
      };
    },
    delete: async (id: string): Promise<void> => {
      await pb.files.delete(id);
    },
    listOrphans: async () => {
      return await pb.files.listOrphans();
    },
    resolveOrphans: async (action: 'flush_storage' | 'register_storage' | 'flush_db') => {
      return await pb.files.resolveOrphans(action);
    },
    getFileUrl: (filename: string): string => {
      // The SDK returns a promise only for signed URLs, which we never request.
      const url = pb.files.getFileUrl(filename);
      return typeof url === 'string' ? url : '';
    },
  },

  scripts: {
    list: async (): Promise<{
      local: Script[];
      shared: Script[];
      root_total: number;
      transparency_enabled: boolean;
    }> => {
      const res = await pb.scripts.list();

      // Fallback for older server versions returning array directly
      if (Array.isArray(res)) {
        return {
          local: res.map((s) => ({
            ...s,
            id: s.id.toString(),
            target_collection: s.target_collection || '',
            visibility: readVisibility(s),
          })),
          shared: [],
          root_total: 0,
          transparency_enabled: false,
        };
      }

      // Map new compound response
      const local = (res.local || []).map((s) => ({
        ...s,
        id: s.id.toString(),
        target_collection: s.target_collection || '',
        visibility: readVisibility(s),
      }));

      const shared = (res.shared || []).map((s) => ({
        ...s,
        id: s.id.toString(),
        target_collection: s.target_collection || '',
        visibility: readVisibility(s),
        isShared: true, // Flag to disable editing in UI
      }));

      return {
        local,
        shared,
        root_total: res.root_total || 0,
        transparency_enabled: res.transparency_enabled || false,
      };
    },
    create: async (data: Partial<Script>): Promise<Script> => {
      // FIX 5: Cast Partial<Script> to any to satisfy Omit type in SDK
      const res = await pb.scripts.create(data);
      return { ...data, id: res.id } as Script;
    },
    delete: async (id: string): Promise<void> => {
      await pb.scripts.delete(id);
    },
    run: async (name: string, variables: Record<string, unknown>): Promise<unknown> => {
      return await pb.scripts.run(name, variables);
    },
    export: async (format: 'json' | 'txt' = 'json') => {
      const res = await rawFetch(`/admin/export-scripts?format=${format}`);
      const blob = await res.blob();
      const disposition = res.headers.get('Content-Disposition');
      let filename = `scripts.${format}`;
      if (disposition && disposition.indexOf('filename=') !== -1) {
        const matches = /filename[^;=\n]*=((['"]).*?\2|[^;\n]*)/.exec(disposition);
        if (matches != null && matches[1]) {
          filename = matches[1].replace(/['"]/g, '');
        }
      }
      downloadBlob(blob, filename);
    },
    import: async (file: File) => {
      const formData = new FormData();
      formData.append('file', file);
      return rawFetchWithBody('/admin/import-scripts', formData);
    },
  },

  templates: {
    list: async (): Promise<Template[]> => {
      const res = await pb.templates.list();
      return res.map((t) => ({
        ...t,
        id: t.id.toString(),
        script_id: t.script_id ? t.script_id.toString() : null,
        created_at: (t as { created_at?: string }).created_at ?? new Date().toISOString(),
      }));
    },
    create: async (data: Partial<Template>) => {
      // FIX 6: Cast Partial<Template> to any
      await pb.templates.create(data);
    },
    update: async (id: string, data: Partial<Template>) => {
      await pb.templates.update(id, data);
    },
    delete: async (id: string) => {
      await pb.templates.delete(id);
    },
    export: async (format: 'json' | 'txt' = 'json') => {
      const res = await rawFetch(`/admin/export-templates?format=${format}`);
      const blob = await res.blob();
      const disposition = res.headers.get('Content-Disposition');
      let filename = `templates.${format}`;
      if (disposition && disposition.indexOf('filename=') !== -1) {
        const matches = /filename[^;=\n]*=((['"]).*?\2|[^;\n]*)/.exec(disposition);
        if (matches != null && matches[1]) {
          filename = matches[1].replace(/['"]/g, '');
        }
      }
      downloadBlob(blob, filename);
    },
    import: async (file: File) => {
      const formData = new FormData();
      formData.append('file', file);
      return rawFetchWithBody('/admin/import-templates', formData);
    },
  },

  ai: {
    getActions: async (): Promise<AiAction[]> => {
      const res = await pb.ai.getActions();
      return res.map((a) => ({
        ...a,
        id: a.id.toString(),
        system_prompt: a.system_prompt || '',
        config: a.config || {},
      }));
    },
    createAction: async (data: Partial<AiAction>) => {
      await pb.ai.createAction(data);
    },
    deleteAction: async (id: string) => {
      await pb.ai.deleteAction(id);
    },
    run: async (
      slug: string,
      variables: Record<string, string>,
      onChunk?: (text: string) => void
    ) => {
      return await pb.ai.run(slug, variables, onChunk);
    },

    // [NEW] Scoped AI Architect Session Calls (Child Context - routed automatically to the Sandbox)
    getSession: async () => await pb.ai.getSession(),
    chat: async (prompt: string, model: string) => await pb.ai.chat(prompt, model),
    applySessionChanges: async () => await pb.ai.applySessionChanges(),

    listPlugins: async () => {
      return await pb.ai.listPlugins();
    },
    codeEdit: async (prompt: string, currentCode: string, contextType: string, model: string) => {
      return await pb.ai.editCode(prompt, currentCode, contextType, model);
    },
    exportActions: async () => {
      const res = await pb.ai.exportActions();
      downloadBlob(res, 'ai_actions.json');
    },
    importActions: async (file: File) => {
      return await pb.ai.importActions(file);
    },
  },

  logs: {
    list: async (
      page = 1,
      perPage = 50,
      level = '',
      source = '',
      search = '',
      type = 'system'
    ): Promise<{ items: SystemLog[]; total: number }> => {
      try {
        const res = await pb.logs.list(page, perPage, level, source, search, type);
        return {
          items: res.items.map((l) => ({
            id: l.id.toString(),
            level: l.level,
            message: l.message,
            source: l.source,
            timestamp: l.timestamp,
            meta: l.meta || null, // [NEW] Pass down JSON meta payload
          })),
          total: res.total,
        };
      } catch {
        return { items: [], total: 0 };
      }
    },
  },

  getVersions: async (): Promise<AppVersions> => {
    try {
      const res = await fetch('/version');
      if (!res.ok) throw new Error('Failed to fetch versions');
      return await res.json();
    } catch (e) {
      console.error(e);
      return { root: '0.0.0', api: '0.0.0', core: '0.0.0', vector: '0.0.0' };
    }
  },
};
