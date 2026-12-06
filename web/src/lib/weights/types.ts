// Wire records used by the Weights endpoints.
export type Transfer =
  | {state: 'not_downloaded'}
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
export interface Group {
  id: string; display_name: string; base_repo: string | null;
  total_downloads: number; max_likes: number;
  sources: {repo: string; author: string; gated: boolean; license: string | null}[];
}
export interface Details {
  repo: string;
  variants: (Omit<Variant, 'id' | 'active'> & {weight_id: string})[];
  card: null | {
    summary: string; architecture: string | null; parameters: string | null;
    context_length: number | null; license: string | null; pipeline_tag: string | null;
    last_modified: string | null; source_url: string;
  };
}
export type Action = 'download' | 'pause' | 'cancel' | 'load' | 'delete';
