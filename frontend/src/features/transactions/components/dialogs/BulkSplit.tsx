import { useState } from 'react';
import { groupOptions, useSplitGroups } from '@/features/split-groups';
import { Button, ButtonVariant, Combobox, Field, MultiCombobox } from '@/ui';
import type { ImportApi } from '../../hooks/useImport';
import { usePeople } from '../../hooks/useTxQueries';
import { whoIn } from '../../lib/importSplits';
import { personOptions } from '../../lib/options';
import styles from './Dialogs.module.css';

const NOBODY = { groupId: '', personIds: [] as string[] };

/** Splits every ticked row with the same people or group, and says what it did. */
export function BulkSplit({ imp, onApplied }: { imp: ImportApi; onApplied: () => void }) {
  const people = usePeople();
  const groups = useSplitGroups();
  const [who, setWho] = useState(NOBODY);
  const [done, setDone] = useState('');
  const { selected, transfers } = imp.state;
  const kept = [...selected].filter((id) => transfers[id]).length;
  const count = selected.size - kept;
  // Nobody to split with in a group that has no members.
  const withMembers = groups.data?.filter((g) => g.members.length > 0) ?? [];

  const apply = () => {
    imp.splitSelected(who);
    const group = withMembers.find((g) => g.id === who.groupId);
    const names = personOptions(people.data).filter((o) => who.personIds.includes(o.value));
    const rows = `${count} ${count === 1 ? 'row' : 'rows'}`;
    const left = kept ? ` ${kept} ${kept === 1 ? 'transfer' : 'transfers'} left as is.` : '';
    setDone(`${rows} split with ${group?.name ?? whoIn(names.map((n) => n.label))}.${left}`);
    setWho(NOBODY);
    onApplied();
  };

  return (
    <div className={styles.bulkSplit}>
      <Field label="Split selected rows with" plain>
        <MultiCombobox
          value={who.personIds}
          onChange={(personIds) => setWho({ groupId: '', personIds })}
          options={personOptions(people.data)}
          allLabel={count ? 'Pick people' : 'Tick rows first'}
          searchPlaceholder="Search people"
          disabled={count === 0}
        />
      </Field>
      {withMembers.length > 0 ? (
        <Field label="Or a split group" plain>
          <Combobox
            value={who.groupId || null}
            onChange={(id) =>
              setWho({
                groupId: id ?? '',
                personIds:
                  withMembers.find((g) => g.id === id)?.members.map((m) => m.person_id) ?? [],
              })
            }
            options={groupOptions(withMembers)}
            placeholder="No group"
            searchPlaceholder="Search groups"
            clearable
            disabled={count === 0}
          />
        </Field>
      ) : null}
      <Button
        variant={ButtonVariant.Secondary}
        disabled={count === 0 || who.personIds.length === 0}
        onClick={apply}
      >
        Split equally
      </Button>
      <p className={styles.hint} role="status">
        {done}
      </p>
    </div>
  );
}
