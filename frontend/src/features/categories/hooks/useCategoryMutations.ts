/**
 * Category writes. A category shows up in the ledger, budgets and
 * analytics, so every write refreshes those too.
 */
import {
  useMutation,
  useQueryClient,
  type Query,
  type QueryClient,
  type QueryKey,
} from '@tanstack/react-query';
import { createCategory, deleteCategory, updateCategory } from '@/api/categories';
import { keys } from '@/api/keys';
import type { Category, QueryParams } from '@/api/types';
import { toast } from '@/ui';
import { buildCategoryRequest, type CategoryFormValues } from '../forms/categoryForm';

/** True for a transactions list whose `category_id` filter (comma separated) names `id`. */
function filtersByCategory(queryKey: QueryKey, id: string): boolean {
  return queryKey.some((part) => {
    const ids = (part as QueryParams | null)?.category_id;
    return typeof ids === 'string' && ids.split(',').includes(id);
  });
}

function refresh(qc: QueryClient, deletedId?: string) {
  for (const k of [keys.categories.all, keys.budgets.all, keys.analytics.all])
    void qc.invalidateQueries({ queryKey: k });
  // The server answers 404 for a deleted category, and its own page is still open at this
  // point: lists filtered by it go stale without asking again.
  const namesDeleted = (q: Query) => !!deletedId && filtersByCategory(q.queryKey, deletedId);
  const queryKey = keys.transactions.all;
  void qc.invalidateQueries({ queryKey, predicate: (q) => !namesDeleted(q) });
  void qc.invalidateQueries({ queryKey, predicate: namesDeleted, refetchType: 'none' });
}

export function useSaveCategory(before: Category | undefined) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (v: CategoryFormValues): Promise<Category> =>
      before
        ? updateCategory(before.id, buildCategoryRequest(v, before))
        : createCategory(buildCategoryRequest(v)),
    onSuccess: (saved) => {
      refresh(qc);
      toast.success(before ? 'Category saved' : 'Category created', { description: saved.name });
    },
  });
}

export function useDeleteCategory() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (c: Category) => deleteCategory(c.id),
    onSuccess: (_v, c) => {
      refresh(qc, c.id);
      toast.success('Category deleted', { description: c.name });
    },
  });
}
