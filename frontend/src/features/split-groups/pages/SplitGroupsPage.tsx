import { Download, Plus, Search } from 'lucide-react';
import { useMemo } from 'react';
import { z } from 'zod';
import { PageActions } from '@/app/shell/PageActions';
import { u, useUrlState } from '@/lib/urlState';
import {
  Button,
  ButtonVariant,
  ControlSize,
  EmptyState,
  Field,
  Input,
  Panel,
  PanelState,
  Skeleton,
} from '@/ui';
import { activeProviders } from '@/features/people/lib/splitLink';
import { Warning } from '../components/Notice';
import { SplitGroupDialogsProvider } from '../components/SplitGroupDialogsProvider';
import { SplitGroupRow } from '../components/SplitGroupRow';
import { useSplitGroupDialogs } from '../hooks/splitGroupDialogs';
import {
  useProviderGroups,
  useSplitGroups,
  useSplitProviders,
} from '../hooks/useSplitGroupQueries';
import type { SplitGroup } from '@/api/types';
import styles from '../components/SplitGroups.module.css';

const listSchema = z.object({ q: u.string() });

/** `/split-groups`: the sets of people you split with, and where their expenses file. */
export function SplitGroupsPage() {
  return (
    <SplitGroupDialogsProvider>
      <SplitGroupsView />
    </SplitGroupDialogsProvider>
  );
}

function AddButton() {
  const dialogs = useSplitGroupDialogs();
  return (
    <Button
      variant={ButtonVariant.Primary}
      icon={<Plus aria-hidden />}
      onClick={() => dialogs.openCreate()}
    >
      Add group
    </Button>
  );
}

/** Nothing to import from until a provider is connected. */
function ImportButton() {
  const dialogs = useSplitGroupDialogs();
  const providers = useSplitProviders();
  if (activeProviders(providers.data ?? []).length === 0) return null;
  return (
    <Button icon={<Download aria-hidden />} onClick={() => dialogs.openImport()}>
      Import group
    </Button>
  );
}

function SplitGroupsView() {
  const groups = useSplitGroups();
  return (
    <div>
      <PageActions>
        <ImportButton />
        <AddButton />
      </PageActions>
      <PanelState
        query={groups}
        skeleton={<ListSkeleton />}
        empty={(list) =>
          list.length === 0 ? (
            <Panel>
              <EmptyState
                title="No groups yet"
                description="A group is a set of people you split with often. Pick it on a transaction instead of naming everyone, and the expense files in the matching Splitwise group."
                action={<AddButton />}
              />
            </Panel>
          ) : null
        }
      >
        {(list) => <SplitGroupsBody list={list} />}
      </PanelState>
    </div>
  );
}

function SplitGroupsBody({ list }: { list: SplitGroup[] }) {
  const [state, setState] = useUrlState(listSchema);
  // Only Splitwise groups can be linked, so there is one provider to compare with.
  const linkedTo = list.find((g) => g.config)?.config?.split_provider_id ?? null;
  const remote = useProviderGroups(linkedTo);
  const query = state.q.trim().toLocaleLowerCase();
  const shown = useMemo(
    () =>
      query
        ? list.filter(
            (g) =>
              g.name.toLocaleLowerCase().includes(query) ||
              g.members.some((m) => m.person_name.toLocaleLowerCase().includes(query))
          )
        : list,
    [list, query]
  );

  return (
    <div className={styles.panels}>
      <Field label="Search groups" plain>
        <Input
          type="search"
          leading={<Search />}
          placeholder="Group or member name"
          value={state.q}
          onChange={(e) => setState({ q: e.target.value })}
        />
      </Field>
      {remote.error && !remote.data ? (
        <div className={styles.uncompared}>
          <Warning>Could not check whether your linked groups still match Splitwise.</Warning>
          <Button
            size={ControlSize.Sm}
            loading={remote.isFetching}
            onClick={() => void remote.refetch()}
          >
            Check again
          </Button>
        </div>
      ) : null}
      {shown.length > 0 ? (
        <Panel flush>
          <ul className={`${styles.list} moc-stagger`}>
            {shown.map((group) => (
              <SplitGroupRow key={group.id} group={group} remote={remote.data} />
            ))}
          </ul>
        </Panel>
      ) : (
        <Panel>
          <EmptyState title="No groups match" description="Try a different search." />
        </Panel>
      )}
    </div>
  );
}

function ListSkeleton() {
  return (
    <Panel flush>
      <Skeleton lines={4} />
    </Panel>
  );
}
