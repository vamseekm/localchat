// Wire records used by the Weights endpoints.
export type Transfer =
  | {state: 'not_downloaded'}
  | {state: 'queued'; position: number; downloaded_bytes: number; total_bytes: number | null}
  | {state: 'downloading'; downloaded_bytes: number; total_bytes: number | null; bytes_per_sec: number}
  | {state: 'paused'; downloaded_bytes: number; total_bytes: number | null}
  | {state: 'downloaded'; size_bytes: number}
  | {state: 'failed'; message: string};

export interface Variant {
  id: string; repo: string; files: string[]; quantization: string;
  size_bytes: number; active: boolean; download: Transfer;
}
export interface Model {
  id: string; name: string; parameters: string; license: string; variants: Variant[];
}
export interface HubRepo {
  repo: string; author: string; name: string; base_repo: string | null;
  downloads: number; likes: number; gated: boolean; private: boolean;
  license: string | null; created_at: string | null; last_modified: string | null;
  parameters: string | null; context_length: number | null; architecture: string | null;
}
export type AuxiliaryRole = 'draft' | 'vision' | 'calibration' | 'adapter';
export interface AuxiliaryFile {
  path: string; role: AuxiliaryRole; size_bytes: number; files: string[];
}
export interface Details {
  repo: string;
  variants: (Omit<Variant, 'id' | 'active'> & {weight_id: string})[];
  auxiliary_files?: AuxiliaryFile[];
  card: null | {
    summary: string; architecture: string | null; parameters: string | null;
    context_length: number | null; license: string | null; pipeline_tag: string | null;
    created_at?: string | null; last_modified: string | null; source_url: string;
  };
}
export type Action = 'download' | 'pause' | 'cancel' | 'load' | 'unload' | 'delete';
