import { AppSettings } from '../../../types';
import { apiClient, pb } from '../../../lib/apiClient';

// Wire format of the admin settings endpoints (snake_case keys).
interface SettingsApiPayload {
  app_name?: string;
  app_url?: string;
  allow_public_registration?: boolean;
  theme?: AppSettings['theme'];
  app_logo?: string;
  logo_width?: string;
  logo_height?: string;
  log_retention_days?: number;
  max_site_size_mb?: number;
  max_sandbox_storage_mb?: number;
  max_sandbox_vectors?: number;
  max_sandbox_ai_requests?: number;
  image_processing_step?: number;
  disable_introspection?: boolean;
  smtp?: {
    enabled?: boolean;
    block_smtp?: boolean;
    host?: string;
    port?: number;
    username?: string;
    password?: string;
    from_email?: string;
    template_welcome?: string;
    template_reset?: string;
    template_verify?: string;
  };
  storage?: {
    active_driver?: AppSettings['storage']['activeDriver'];
    s3?: {
      enabled?: boolean;
      provider?: AppSettings['storage']['s3']['provider'];
      bucket?: string;
      region?: string;
      endpoint?: string;
      access_key?: string;
      secret_key?: string;
    };
  };
  backups?: {
    enabled?: boolean;
    schedule?: string;
    retention?: number;
    destination?: AppSettings['backups']['destination'];
    include_databases?: boolean;
    include_vectors?: boolean;
    include_uploads?: boolean;
    include_indexes?: boolean;
    include_static_site?: boolean;
  };
  cron_jobs?: AppSettings['cronJobs'];
  security?: {
    cors_allow_all?: boolean;
    cors_origins?: string;
    tenant_transparency?: boolean;
    global_rate_limit?: number;
    tenant_free_rate_limit?: number;
    tenant_pro_rate_limit?: number;
  };
  ai?: {
    enabled?: boolean;
    api_key?: string;
    provider?: string;
  };
}

const mapToFrontend = (apiData: SettingsApiPayload): AppSettings => {
  return {
    appName: apiData.app_name || 'ApexKit',
    appUrl: apiData.app_url || 'http://localhost:5000',
    allowPublicRegistration: apiData.allow_public_registration || false,
    theme: apiData.theme || 'system',
    appLogo: apiData.app_logo || '',
    logoWidth: apiData.logo_width || '',
    logoHeight: apiData.logo_height || '',
    logRetentionDays: apiData.log_retention_days || 30,
    maxSiteSizeMb: apiData.max_site_size_mb || 5,
    maxSandboxStorageMb: apiData.max_sandbox_storage_mb || 100,
    maxSandboxVectors: apiData.max_sandbox_vectors || 1000,
    maxSandboxAiRequests: apiData.max_sandbox_ai_requests || 100,
    imageProcessingStep: apiData.image_processing_step || 10,
    disableIntrospection: apiData.disable_introspection ?? false,
    smtp: {
      enabled: apiData.smtp?.enabled || false,
      blockSmtp: apiData.smtp?.block_smtp || false, // <--- NEW MAPPING
      host: apiData.smtp?.host || '',
      port: apiData.smtp?.port || 587,
      username: apiData.smtp?.username || '',
      password: apiData.smtp?.password || '',
      fromEmail: apiData.smtp?.from_email || '',
      template_welcome: apiData.smtp?.template_welcome || '',
      template_reset: apiData.smtp?.template_reset || '',
      template_verify: apiData.smtp?.template_verify || '',
    },
    storage: {
      activeDriver: apiData.storage?.active_driver || 'local',
      s3: {
        enabled: apiData.storage?.s3?.enabled || false,
        provider: apiData.storage?.s3?.provider || 'aws',
        bucket: apiData.storage?.s3?.bucket || '',
        region: apiData.storage?.s3?.region || '',
        endpoint: apiData.storage?.s3?.endpoint || '',
        accessKey: apiData.storage?.s3?.access_key || '',
        secretKey: apiData.storage?.s3?.secret_key || '',
      },
    },
    backups: {
      enabled: apiData.backups?.enabled || false,
      schedule: apiData.backups?.schedule || '0 0 * * *',
      retention: apiData.backups?.retention || 7,
      destination: apiData.backups?.destination || 'local',
      includeDatabases: apiData.backups?.include_databases ?? true,
      includeVectors: apiData.backups?.include_vectors || false,
      includeUploads: apiData.backups?.include_uploads || false,
      includeIndexes: apiData.backups?.include_indexes || false,
      includeStaticSite: apiData.backups?.include_static_site || false,
    },
    cronJobs: apiData.cron_jobs || [],
    apiTokens: [],
    security: {
      corsAllowAll: apiData.security?.cors_allow_all ?? true,
      corsOrigins: apiData.security?.cors_origins || '',
      tenantTransparency: apiData.security?.tenant_transparency ?? false,
      globalRateLimit: apiData.security?.global_rate_limit ?? 600,
      tenantFreeRateLimit: apiData.security?.tenant_free_rate_limit ?? 120,
      tenantProRateLimit: apiData.security?.tenant_pro_rate_limit ?? 3000,
    },
    ai: {
      enabled: apiData.ai?.enabled || false,
      apiKey: apiData.ai?.api_key || '',
      provider: apiData.ai?.provider || '',
    },
  };
};

const mapToApi = (settings: Partial<AppSettings>): Record<string, unknown> => {
  const payload: Record<string, unknown> = {};
  if (settings.appName) payload.app_name = settings.appName;
  if (settings.appUrl) payload.app_url = settings.appUrl;
  if (settings.allowPublicRegistration !== undefined)
    payload.allow_public_registration = settings.allowPublicRegistration;
  if (settings.theme) payload.theme = settings.theme;

  if (settings.appLogo !== undefined) payload.app_logo = settings.appLogo;
  if (settings.logoWidth !== undefined) payload.logo_width = settings.logoWidth;
  if (settings.logoHeight !== undefined) payload.logo_height = settings.logoHeight;

  if (settings.logRetentionDays !== undefined)
    payload.log_retention_days = settings.logRetentionDays;
  if (settings.maxSiteSizeMb !== undefined) payload.max_site_size_mb = settings.maxSiteSizeMb;
  if (settings.maxSandboxStorageMb !== undefined)
    payload.max_sandbox_storage_mb = settings.maxSandboxStorageMb;
  if (settings.maxSandboxVectors !== undefined)
    payload.max_sandbox_vectors = settings.maxSandboxVectors;
  if (settings.maxSandboxAiRequests !== undefined)
    payload.max_sandbox_ai_requests = settings.maxSandboxAiRequests;
  if (settings.imageProcessingStep !== undefined)
    payload.image_processing_step = settings.imageProcessingStep;
  if (settings.disableIntrospection !== undefined)
    payload.disable_introspection = settings.disableIntrospection;

  if (settings.smtp) {
    payload.smtp = {
      enabled: settings.smtp.enabled,
      block_smtp: settings.smtp.blockSmtp, // <--- NEW MAPPING
      host: settings.smtp.host,
      port: settings.smtp.port,
      username: settings.smtp.username,
      password: settings.smtp.password,
      from_email: settings.smtp.fromEmail,
      template_welcome: settings.smtp.template_welcome,
      template_reset: settings.smtp.template_reset,
      template_verify: settings.smtp.template_verify,
    };
  }

  if (settings.storage) {
    payload.storage = {
      active_driver: settings.storage.activeDriver,
      s3: {
        enabled: settings.storage.s3.enabled,
        provider: settings.storage.s3.provider,
        bucket: settings.storage.s3.bucket,
        region: settings.storage.s3.region,
        endpoint: settings.storage.s3.endpoint,
        access_key: settings.storage.s3.accessKey,
        secret_key: settings.storage.s3.secretKey,
      },
    };
  }
  if (settings.security) {
    payload.security = {
      cors_allow_all: settings.security.corsAllowAll,
      cors_origins: settings.security.corsOrigins,
      tenant_transparency: settings.security.tenantTransparency,
      global_rate_limit: settings.security.globalRateLimit,
      tenant_free_rate_limit: settings.security.tenantFreeRateLimit,
      tenant_pro_rate_limit: settings.security.tenantProRateLimit,
    };
  }
  if (settings.cronJobs) {
    payload.cron_jobs = settings.cronJobs;
  }

  if (settings.ai) {
    payload.ai = {
      enabled: settings.ai.enabled,
      api_key: settings.ai.apiKey,
      provider: settings.ai.provider,
    };
  }

  if (settings.backups) {
    payload.backups = {
      enabled: settings.backups.enabled,
      schedule: settings.backups.schedule,
      retention: settings.backups.retention,
      destination: settings.backups.destination,
      include_databases: settings.backups.includeDatabases,
      include_vectors: settings.backups.includeVectors,
      include_uploads: settings.backups.includeUploads,
      include_indexes: settings.backups.includeIndexes,
      include_static_site: settings.backups.includeStaticSite,
    };
  }

  return payload;
};

export const settingsService = {
  get: async (): Promise<AppSettings> => {
    try {
      const res = await pb.admins.getSettings();
      return mapToFrontend(res);
    } catch (e) {
      console.error('Failed to load settings', e);
      return mapToFrontend({});
    }
  },

  update: async (settings: Partial<AppSettings>): Promise<AppSettings> => {
    const payload = mapToApi(settings);
    const res = await pb.admins.updateSettings(payload);
    return mapToFrontend(res);
  },

  testEmail: async (_email: string) => true,
  generateToken: async (name: string, role: string = 'admin') => {
    const res = await apiClient.keys.create(name, role);
    return {
      token: {
        id: res.info.id,
        name: res.info.name,
        key: res.key.substring(0, 8) + '...',
        created: res.info.created,
      },
      rawKey: res.key,
    };
  },
};
