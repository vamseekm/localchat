export type KvCacheQuant = 'f16' | 'q8_0' | 'q4_0';

export type Settings = Omit<
  typeof import('./editor.js').defaults,
  | 'system_prompt'
  | 'idle_unload_minutes'
  | 'max_output_tokens'
  | 'kv_cache_quant'
  | 'openai_api_enabled'
  | 'openai_api_require_key'
> & {
  idle_unload_minutes: number | null;
  context_length: number;
  max_output_tokens: number | null;
  kv_cache_quant: KvCacheQuant;
  openai_api_enabled?: boolean;
  openai_api_require_key?: boolean;
  openai_api_key?: string | null;
  openai_api_base_url?: string | null;
  system_prompt: string | null;
  storage_path: string;
  active_weight_id: string | null;
};

export type PromptPreset = {
  id: string;
  name: string;
  prompt: string;
  created_at: number;
  updated_at: number;
};

export type McpServerStatus = 'disabled' | 'idle' | 'connecting' | 'running' | 'error';

export type McpToolInfo = {
  name: string;
  exposed_name: string;
  description: string;
  parameters_json: string;
};

export type McpEnvPatch = {
  key: string;
  value?: string;
};

export type McpServerView = {
  id: string;
  name: string;
  command: string;
  args: string[];
  cwd: string | null;
  env_keys: string[];
  timeout_secs: number;
  enabled: boolean;
  status: McpServerStatus;
  tools: McpToolInfo[];
  truncated_tools?: number;
  last_error: string | null;
  created_at: number;
  updated_at: number;
};
