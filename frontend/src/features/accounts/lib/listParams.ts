import { z } from 'zod';
import { u } from '@/lib/urlState';
import { ACCOUNT_SORTS } from './accountsModel';

/**
 * `?archived=1` keeps the Archived group open (and makes it linkable);
 * `?sort=` orders the accounts inside each group.
 */
export const listSchema = z.object({
  archived: u.boolean(false),
  sort: u.enum(ACCOUNT_SORTS, 'balance'),
});
