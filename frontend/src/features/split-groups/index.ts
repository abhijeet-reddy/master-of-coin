// Public surface of the split-groups feature.
//
// `features/people` has no index.ts because it is only reached through the router.
// This feature IS consumed cross-feature: the transaction dialog needs the picker and
// the group list, so the surface is declared explicitly rather than letting other
// features reach into its internals.

export { SplitGroupsPage } from './pages/SplitGroupsPage';
export { useSplitGroups, useSplitProviders } from './hooks/useSplitGroupQueries';
export {
  groupOptions,
  memberSummary,
  unmappedMembers,
  wouldBlockSync,
} from './lib/splitGroupModel';
