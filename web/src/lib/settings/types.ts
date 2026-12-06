export type Settings = Omit<typeof import('./editor.js').defaults, 'system_prompt'> & {
  system_prompt: string | null;
  storage_path: string;
  active_weight_id: string | null;
};
