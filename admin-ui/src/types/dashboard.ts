export interface DashboardStats {
  total_requests?: number;
  total_files?: number;
  db_size_mb?: number;
  indexes_size_mb?: number;
  total_records?: number;
  collections_count?: number;
  total_vectors?: number;
}

export interface DashboardChartPoint {
  time?: string;
  requests?: number;
  errors?: number;
  [key: string]: number | string | undefined;
}

export interface DashboardLog {
  id: string;
  level: string;
  message: string;
  source: string;
  timestamp: string;
}

export interface DatabaseSize {
  name: string;
  size_mb: number;
}

export interface VectorModelUsage {
  model: string;
  count: number;
}

export interface IndexSize {
  collection_name: string;
  size_mb: number;
}

export interface TopCollection {
  name: string;
  count: number;
}

export interface DashboardData {
  stats: DashboardStats;
  chart: DashboardChartPoint[];
  recent_logs: DashboardLog[];
  db_sizes: DatabaseSize[];
  vector_models: VectorModelUsage[];
  index_sizes: IndexSize[];
  top_collections: TopCollection[];
}

export interface AppDetails {
  app_name: string;
  version: string;
  scope: string;
  scope_type: string;
  smtp_blocked?: boolean;
  app_url: string;
  local_app_url: string;
  local_base_url: string;
  resources: {
    current_storage_mb: number;
    max_storage_mb: number;
    current_vectors: number;
    max_vectors: number;
    current_ai_requests: number;
    max_ai_requests: number;
    max_temp_storage_mb: number;
    temp_storage_multiplier: number;
  };
}
