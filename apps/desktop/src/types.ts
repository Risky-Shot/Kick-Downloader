export type OutputMode = 'separate' | 'merged';
export type TrimMode = 'accurate' | 'fast';
export type EncoderChoice = 'auto' | 'cpu' | 'nvenc';

export interface RangeInput {
  id: string;
  start: string;
  end: string;
  /** UI-only timeline color. Not sent to the engine. */
  color?: string;
}

export interface Settings {
  dest: string;
  fixture: boolean;
  fixtureBase: string;
  allowLoopback: boolean;
  defaultQuality: string;
  defaultOutput: OutputMode;
  defaultMode: TrimMode;
  defaultEncoder: EncoderChoice;
}

export interface JobRequest {
  source: string;
  quality: string;
  full: boolean;
  ranges: RangeInput[];
  output: OutputMode;
  mode: TrimMode;
  dest: string;
  name?: string;
  encoder: EncoderChoice;
  fixture: boolean;
  fixtureBase: string;
  allowLoopback: boolean;
}

export interface InspectPayload {
  source: string;
  quality: string;
  fixture: boolean;
  fixtureBase: string;
  allowLoopback: boolean;
}

export interface JobRef {
  dest: string;
  jobId: string;
}

export interface ProgressEvent {
  job_id: string;
  revision: number;
  stage: string;
  verified_resources: number;
  total_resources: number;
  bytes_downloaded: number;
  bytes_total: number | null;
  speed_bps: number | null;
  eta_secs: number | null;
  message?: string | null;
}

export interface JobFinished {
  jobId: string;
  ok: boolean;
  report?: unknown;
  error?: ApiError;
}

export interface JobState {
  jobId: string;
  request: JobRequest;
  stage: string;
  revision: number;
  verified: number;
  total: number;
  bytes: number;
  bytesTotal: number | null;
  speed: number | null;
  eta: number | null;
  message: string | null;
  error: ApiError | null;
  report: unknown;
  outputPaths: string[];
  paused: boolean;
}

export interface ApiError {
  code?: string;
  kind?: string;
  message: string;
  recovery?: string;
  retryable?: boolean;
}

export interface JobOutputRecord {
  output_id?: string;
  range_id?: string | null;
  path: string;
  duration_us?: number | null;
  sha256?: string | null;
  state?: string;
}

export interface JobRecord {
  job_id: string;
  source_identity: string;
  source_version: string;
  quality: string;
  output: string;
  mode: string;
  container: string;
  destination: string;
  state: string;
  error_code: string | null;
  error_message: string | null;
  paused?: boolean;
  outputs?: JobOutputRecord[];
}

export interface RangeRow {
  id: string;
  start: string;
  end: string;
}
