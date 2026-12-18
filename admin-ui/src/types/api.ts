import type { AuthUser } from './user';

export interface ListResult<T> {
  items: T[];
  totalItems: number;
  page?: number;
  perPage?: number;
}

export interface AuthResponse {
  token: string;
  user: AuthUser;
}

export interface InstantResult {
  id: number;
  score: number;
  snippet: Record<string, unknown>; // The stored fields from Tantivy
}
