export const errorMessage = (error: unknown, fallback = 'Request failed'): string => {
  if (error instanceof Error) return error.message;
  if (typeof error === 'string' && error.trim()) return error;
  return fallback;
};
