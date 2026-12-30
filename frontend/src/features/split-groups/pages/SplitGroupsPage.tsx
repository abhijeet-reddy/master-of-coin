import { Plus, Search } from 'lucide-react';
import { useMemo } from 'react';
import { z } from 'zod';
import { PageActions } from '@/app/shell/PageActions';
import { u, useUrlState } from '@/lib/urlState';
import { Button, ButtonVariant, EmptyState, Field, Input, Panel, PanelState, Skeleton } from '@/ui';
import { SplitGroupDialogsProvider } from '../components/SplitGroupDialogsProvider';
import { SplitGroupRow } from '../components/SplitGroupRow';
import { useSplitGroupDialogs } from '../hooks/splitGroupDialogs';
import { useSplitGroups } from '../hooks/useSplitGroupQueries';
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

function SplitGroupsView() {
  const groups = useSplitGroups();
  return (
    <div>
      <PageActions>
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
      {shown.length > 0 ? (
        <Panel flush>
          <ul className={`${styles.list} moc-stagger`}>
            {shown.map((group) => (
              <SplitGroupRow key={group.id} group={group} />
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
