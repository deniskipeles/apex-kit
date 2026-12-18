import { apiClient } from '../../../lib/apiClient'; // Import pb instance directly if needed

export const recordsService = {
  list: (collectionId: string, page = 1, perPage = 20, expand = '', filter = {}, sort = '-id') => {
    return apiClient.records.list(collectionId, page, perPage, expand, filter, sort);
  },
  create: (collectionId: string, data: Record<string, unknown>) => {
    return apiClient.records.create(collectionId, data);
  },
  update: (collectionId: string, recordId: string, data: Record<string, unknown>) => {
    return apiClient.records.update(collectionId, recordId, data);
  },
  delete: async (collectionId: string, recordId: string) => {
    await apiClient.records.delete(collectionId, recordId);
  },
  instantSearch: (collectionId: string, query: string) => {
    return apiClient.records.instantSearch(collectionId, query);
  },
  searchRecords: (collectionId: string, query: string) => {
    return apiClient.records.recordsSearchOSE(collectionId, query);
  },
  // [RENAMED] Complete alignment with the new engine signature
  searchRecordsWithSQLQueryEngine: (collectionId: string, query: Record<string, unknown>) => {
    return apiClient.records.searchRecordsWithSQLQueryEngine(collectionId, query);
  },
  getOne: async (collectionId: string, recordId: string, expand = '') => {
    return await apiClient.records.getOne(collectionId, recordId, expand);
  },
};
