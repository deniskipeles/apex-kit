export * from './collection';
export * from './record';
export * from './user';
export * from './settings';
export * from './api';
export * from './files';
export * from './dashboard';

export interface AppVersions {
  root: string;
  api: string;
  core: string;
  vector: string;
}

// Script Types
export interface Script {
  id: string;
  name: string;
  // The server stores this as a free-form string; the literals only drive
  // autocomplete.
  trigger_type:
    | 'manual'
    | 'cron'
    | 'before_create'
    | 'after_create'
    | 'before_update'
    | 'after_update'
    | 'before_delete'
    | 'after_delete'
    | (string & {});
  code: string;
  target_collection: string;
  active: boolean;
  visibility: 'public' | 'private';
  // Set by the API layer for scripts inherited from the root scope (read-only in the UI).
  isShared?: boolean;
}

// Templates
export interface ScriptImportResult {
  created: number;
  updated: number;
  errors: string[];
}

export interface Template {
  id: string;
  slug: string;
  content: string;
  script_id: string | null;
  created_at: string;
}

export interface AiActionConfig {
  provider?: 'gemini' | 'openai' | 'anthropic' | (string & {});
  grounding?: boolean;
  streaming?: boolean;
  url_context?: boolean;
  temperature?: number;
  max_tokens?: number;
}

export interface AiAction {
  id: string;
  slug: string;
  name: string;
  model: string;
  system_prompt?: string;
  template: string;
  config?: AiActionConfig;
}

export interface AiSession {
  id: string;
  name: string;
  messages: ChatMessage[];
  current_manifest?: AppManifest | null;
  pending_manifest?: AppManifest | null;
  diff_summary?: string | null;
  last_error?: string;
  created_at: string;
}

export interface ChatMessage {
  role: 'user' | 'assistant' | 'system' | 'error';
  content: string;
}

export interface AppManifest {
  app_name: string;
  collections: Array<Record<string, unknown>>;
  scripts: Array<Record<string, unknown>>;
  templates: Array<{ slug: string } & Record<string, unknown>>;
}

export interface Plugin {
  id: string;
  name: string;
  version: string;
  description?: string;
  manifest: Record<string, unknown>;
  created_at: string;
}

export interface SiteFile {
  path: string;
  size: number;
}
