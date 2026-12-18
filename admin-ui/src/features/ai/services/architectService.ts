import { apiClient } from '../../../lib/apiClient';
import { AiSession, Plugin, SandboxMetadata } from '../../../types';

export const architectService = {
  listSessions: async (): Promise<SandboxMetadata[]> => {
    try {
      const list = await apiClient.root.listSandboxes();

      if (!Array.isArray(list)) {
        console.warn('apiClient.root.listSandboxes did not return an array:', list);
        return [];
      }

      // The SDK metadata type omits the vector and AI quota fields the server returns.
      return list as SandboxMetadata[];
    } catch (e) {
      console.error('Failed to load listSessions:', e);
      return [];
    }
  },

  createSession: async (
    name: string,
    initialPrompt?: string,
    model?: string,
    cloneStrategy?: string,
    cloneRecordLimit?: number,
    collections?: string[],
    scripts?: string[],
    templates?: string[]
  ): Promise<SandboxMetadata> => {
    // The SDK type omits the scope fields the server returns.
    return (await apiClient.root.createSandbox({
      name,
      clone_strategy: cloneStrategy || 'none',
      clone_record_limit: cloneRecordLimit,
      model,
      initial_prompt: initialPrompt,
      collections,
      scripts,
      templates,
    })) as SandboxMetadata;
  },

  chat: async (prompt: string, model: string): Promise<AiSession> => {
    return await apiClient.ai.chat(prompt, model);
  },

  applySessionChanges: async (): Promise<AiSession> => {
    return await apiClient.ai.applySessionChanges();
  },

  publish: async (id: string): Promise<Plugin> => {
    return await apiClient.root.publishSandbox(id);
  },

  listPlugins: async (): Promise<Plugin[]> => {
    return await apiClient.ai.listPlugins();
  },

  codeEdit: async (prompt: string, currentCode: string, contextType: string, model: string) => {
    return await apiClient.ai.codeEdit(prompt, currentCode, contextType, model);
  },
};
