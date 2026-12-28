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
