// Wire records used by the Weights endpoints.
export type WeightSource = 'hub' | 'local';
export type Transfer =
  | {state: 'not_downloaded'}
  | {state: 'queued'; position: number; downloaded_bytes: number; total_bytes: number | null}
  | {state: 'downloading'; downloaded_bytes: number; total_bytes: number | null; bytes_per_sec: number}
  | {state: 'paused'; downloaded_bytes: number; total_bytes: number | null}
  | {state: 'downloaded'; size_bytes: number}
  | {state: 'missing'}
  | {state: 'failed'; message: string};

export type MemoryKind = 'unified' | 'discrete_gpu' | 'system_ram';
export interface HostMemory {
  kind: MemoryKind;
  total_ram_bytes: number;
  gpu_memory_bytes: number | null;
  usable_bytes: number;
}
export type MemoryFitLevel = 'fits' | 'tight' | 'too_large';
export interface MemoryFit {
  level: MemoryFitLevel;
  estimated_bytes: number;
  weights_bytes: number;
  vision_bytes?: number;
  kv_overhead_bytes: number;
  budget_bytes: number;
}

export interface Variant {
  id: string; repo: string; files: string[]; quantization: string;
  size_bytes: number; active: boolean; download: Transfer; fit?: MemoryFit | null;
  source?: WeightSource; local_path?: string | null;
  supports_vision?: boolean;
  vision_size_bytes?: number | null;
  vision_quantization?: string | null;
  vision_id?: string | null;
  vision_path?: string | null;
  vision_missing?: boolean;
}
export interface VisionSidecar {
  id: string;
  repo: string;
  model_name: string;
  quantization: string;
  files: string[];
  size_bytes: number;
  download: Transfer;
  in_use?: boolean;
}
export interface VisionDownloadOption {
  files: string[];
  size_bytes: number;
  quantization?: string | null;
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
  weight_id?: string | null; quantization?: string | null; download?: Transfer | null;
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
export type VisionAction = 'download' | 'pause' | 'cancel' | 'delete';
