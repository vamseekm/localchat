export type Settings = Omit<typeof import('./editor.js').defaults, 'system_prompt' | 'idle_unload_minutes'> & {
  idle_unload_minutes: number | null;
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
