export interface RecordFilter {
  op: string;
  val: string;
}

export type RecordFilterMap = Record<string, RecordFilter>;

export interface AppRecord {
  id: string;
  collectionId: string;
  collectionName: string;
  created: string;
  updated: string;
  data?: Record<string, unknown>;
  [key: string]: unknown;
}
