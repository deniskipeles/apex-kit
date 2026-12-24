import { useCallback, useState } from 'react';

export const usePagination = (initialPage = 1, initialPerPage = 20) => {
  const [page, setPage] = useState(initialPage);
  const [perPage, setPerPage] = useState(initialPerPage);

  // Stable identities: pages list these in effect dependencies, and a new
  // function each render re-arms their fetch effects on every render.
  const nextPage = useCallback(() => setPage((p) => p + 1), []);
  const prevPage = useCallback(() => setPage((p) => Math.max(1, p - 1)), []);
  const goToPage = useCallback((p: number) => setPage(p), []);

  return {
    page,
    perPage,
    setPage: goToPage,
    setPerPage,
    nextPage,
    prevPage,
  };
};
